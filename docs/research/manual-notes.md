# East Tester ET4510 LCR 数字电桥 —— 远程控制/SCPI 资料调研笔记

- 调研时间：2026-12-08
- 调研执行：subagent `manual-hunter`（受 `lead` 指派）
- 目标设备：East Tester ET4510，`*IDN?` 返回
  `ZC,ET4510         ,V6.00.2522.079,V1.14.2437.010,10772639009`
- 已知实测事实（来自 lead）：`*IDN?` 可用；`FETC?` 返回两个逗号分隔浮点数；未知命令返回 `cmd err\r\n`
- 结论先行：**真正的命令集不在用户手册里**。用户手册第 10 节原文只有一句
  "A little. (If necessary, please contact the manufacturer to ask for it.)"。
  但本调研找到了厂商流出的 **SCPI 通信协议 PDF**（11 页旧版 + 13 页新版），
  并用 **固件字符串、两个第三方实测驱动、厂商官方上位机** 交叉印证了命令集。
  命令清单本身准确性高；只有少数条目（LIST/COMP/OUTP 子系统的细节、
  两条未文档化命令）需要上机确认。

> 注：厂商是 **杭州中创电子有限公司（Hangzhou Zhongchuang Electronics / East Tester）**，
> `*IDN?` 里的 `ZC` 即 Zhongchuang。网络上"常州众诚/EST"的说法与 IDN 不符，本报告以
> 杭州中创为准。同硬件还有 RuoShui 4090x/4091x、Mustool 等贴牌，SCPI 方言相同。

---

## 0. 结论摘要（给赶时间的人）

1. **最可信来源**：13 页《Benchtop LCR Meter SCPI Communication Protocol》
   （文件名 `20230306_ET44_ET45_SCPI_.pdf`，PDF 元数据标题为"ET35数字电桥SCPI通讯协议"，
   创建日期 2023-03-06）。它比厂商官网下载页提供的 11 页版
   （`et44et45_scpi-protocol2023.pdf`）**多出** `*TRG`、`OUTPut:RESistance`、
   `FUNCtion:COM/COMValue`、`LIST` 整个子系统、`SYSTem:BEEPer:PASS/FAIL`、
   `SYSTem:STARt`、`SYSTem:SOURce` 等条目。
2. **交叉验证**：该命令集被以下独立来源同时印证——
   ① 固件 `ET44_V6.00.2522.079` 的命令名/状态字符串（**与目标机固件号完全一致**）；
   ② GitHub `philpagel/ET44.py` 驱动（实测 ET4410，支持 ET4510）；
   ③ TestController 的 `East Tester ET4xxx` 设备定义（TheDefpom 实测 ET4401）；
   ④ 厂商官方上位机 `LCR4X_ENG.exe`（2020 版）里的 SCPI 命令字符串；
   ⑤ EEVblog 与韩国 2cpu 论坛用户的实测帖。
3. **已确认的通信参数**：9600 8N1、无校验、无硬件流控；USB 是 CDC-ACM 虚拟串口
   （厂商早期用 STM32，新机型改用 Nations N32G455；对主机都是 VCP，**不是 USBTMC**，
   用 pyserial 打开 `/dev/ttyACM*`）；请求帧尾 `0x0A`（建议发送
   `\r`+`\n`），响应以行结束；**每条命令都有应答**（`exec success` / `cmd err` /
   `exec err`，查询命令返回数据）。
4. **命令集可用性估计**：查询类命令约 95% 可靠（手册 + 固件 + 两个驱动三重印证）；
   设置类命令约 90%；`LIST` / `COMParator` / `OUTPut` 约 70%（文档有、但第三方驱动
   都未实现，且旧固件可能不支持）；未文档化命令 `FETCH:INT?` 约 60%、`*ET?` 约 40%。
5. **必须注意的版本差异**：`FETC?` 在 2021 年旧固件（TestController 记录于 ET4401）
   返回 4 段 `模式,数值,模式,数值`（如 `Ls,-816.80uH,¦È,-81.61deg`）；在 V6.00.25xx
   固件（本机、韩国 ET4510 用户、ET44.py 驱动）返回 **2 个纯数字**。**解析器要容错**。
6. **明确没找到**：显式量程设置命令、列表扫描逐点结果回读命令、夹具/补偿的更多控制、
   流式连续采集命令、完整错误队列（`*ESR?`/`*STB?`）、官方中文版编程手册、LabVIEW 驱动。
   详见 §4。

---

## 1. 设备与接口基本事实（来源：官方用户手册 + SCPI 协议 + 固件 + 实测）

### 1.1 `*IDN?` 返回格式

`<manufacturer>,<model>,<firmware>,<hardware>,<SN><NL>`

- `<manufacturer>` = `ZC`（杭州中创 Zhongchuang）
- `<model>` = `ET4510`，注意**后面补了空格**（`ET4510         `，宽度约 16 字符），
  解析时必须 `strip()`。ET44.py 就是这样处理的。
- `<firmware>` = 固件版本，如 `V6.00.2522.079`
- `<hardware>` = 硬件版本，如 `V1.14.2437.010`
- `<SN>` = 序列号
- 三个来源一致：13 页 SCPI PDF §2.1；ET44.py `instrument.py`；EEVblog 用户实测记录
  （TestController 会把字段顺序显示错，是上位机解析问题，不是仪器问题）。

### 1.2 USB 接口

- USB 接口就是 **CDC-ACM 虚拟串口（VCP）**，系统里出现为 `/dev/ttyACM0`（Linux）
  或 `COMx`（Windows），**不是 USBTMC**，因此不能用 VISA 的 USBTMC 后端，
  用 pyserial 直接开串口即可。韩国 2cpu 论坛的 ET4510 实测帖明确说明这一点
  （"STM32 虚拟 COM 口，不是 USBTMC"）；EEVblog 拆机显示老机型 MCU 是 STM32F103、
  新机型是 Nations N32G455/N32G457，但 USB 设备类不变。
  ET44.py 示例也用 `ASRL/dev/ttyACM0::INSTR`（PyVISA 的串口资源名）。
- 手册 §9.1：USB 用于与计算机联机通信，"reference SCPI part of communication protocol"。

### 1.3 RS232 接口（手册 §9.2）

- DB9 孔座，简化的 RS232 子集：pin 3 = TXD，pin 2 = RXD，pin 5 = GND（手册表 9-1）。
- 通信参数（13 页 SCPI PDF §1.3 原文）：
  - 波特率 **9600**
  - 无帧头、无校验、8 位数据、1 位停止位、无硬件流控
  - 指令帧格式 = 无帧头 + 指令内容 + 无校验 + **0A（帧尾，即 LF）**
  - "Using carriage return to return"（响应以回车结束）；PDF 里的串口助手截图：
    串口 COM4、9600、帧尾 HEX `0a`、发送 `FETCH?`、收到 `-1e+15, 1.08885e+10`
- 实测补充（EEVblog 多位用户）：
  - 默认 9600 8N1；**行结束用 `\r\n` 最稳**（EEVblog："you have to use `\r\n` for line termination"）。
  - 仪器系统设置页（按 SET → 右方向键翻到第二页）可改波特率。手册表 5-1 **没有写这一项**，
    但固件字符串表里确实存在选项：`1200 / 2400 / 4800 / 9600 / 19200 / 38400 / 57600 / 115200`
    （见证据文件 `evidence/firmware_V6.00.2522.079_scpi_strings.txt` §4）。
    默认 9600；改过波特率后上位机要同步改。
  - 波特率只影响 SCPI 通信；固件升级 bootloader 用的是另一套（升级工具 data.ini 里写 19200），
    跟 SCPI 无关。

### 1.4 应答规则（**重要，手册和 PDF 都没写全**）

固件 `V6.00.2522.079` 里有三个状态字符串：
`exec success`（命令执行成功）、`cmd err`（未知/语法错误命令）、`exec err`（命令执行失败）。

- 也就是说：**即使是不带 `?` 的设置命令，仪器也会回一行应答**，上位机必须读走这一行，
  否则下一条命令的应答会错位。
- lead 实测"未知命令返回 `cmd err`"，与固件字符串完全吻合。
- ET44.py 的 `write()` 实现就是"发命令→读一行→判断是否为 `exec success`"。
  （注意：ET44.py 源码里把失败串写成 `execu err`，而固件实际是 `exec err`，
  这是一个小 bug；写驱动时应以固件字符串 `exec err` 为准。）
- 本地/远程模式下的应答行为可能不同：ET43x 手持系列"本地模式不应答、远程模式才应答
  `exec success`"（`et43` PyPI 包文档明确如此）。ET44/ET45 台式机按 ET44.py 的实测是
  一直应答的；若遇到不应答，先发 `SYST:REM` 进入远程模式再试。
- **一条一条发**：TestController 定义作者记录："Meter may not respond to multiple command SCPI,
  it will only see the first command!"（用 `;` 串联的多条命令只执行第一条）。因此不要用
  `;` 拼接命令，每条单独发送并等应答，命令间隔建议 100–500 ms。
- 设置类命令后建议等 50–500 ms（TestController 用 readingDelay=2 s、modeChangeDelay=4 s；
  保守可先照抄它）。频率/量程/电平改变后要等仪器重新稳定再 `FETC?`。

### 1.5 远程/本地模式

- `SYSTem:REMote` 进入远程（前面板按键被锁，屏幕右下角消息栏显示 `REMOTE`）。
- `SYSTem:LOCal` 返回本地。TestController 作者备注：`SYST:LOC` 有时"不生效、会留在 REMOTE"，
  需要再试或按键解锁。
- 手册 §4 消息栏说明：本地/远程切换必须由 SCPI 命令完成，远程模式下键盘不可用，
  设备默认本地模式。

### 1.6 其它行为

- 测量触发源（`SYSTem:SOURce`）有 `INT`（内部连续触发，默认）/ `MAN`（前面板 TOL% 键手动触发）/
  `EXT`（Handler 接口外部触发）。`*TRG` 产生一次触发。
- 仪器前面板消息栏显示的设置项（手册截图）：
  `FUNC: Cp-D  LEVEL: 1V  BIAS: 0mV / FREQ: 1kHz  RANGE: AUTO  COMP: OFF / ROUT: 100Ω  SPEED: SLOW  LIST: OFF`。
  与 SCPI 子系统一一对应（FUNC/LEVEL/BIAS/FREQ/RANGE/COMP/ROUT/SPEED/LIST）。

---

## 2. 命令集（逐条，标注确认程度）

**图例**
- ✅✅ = 手册（13 页 SCPI PDF）+ 至少一个实测驱动/官方软件印证
- ✅ = 手册确认（13 页 PDF）；11 页旧版也有
- 🆕 = 只在 13 页新版 PDF 中有（11 页旧版没有）
- 🔧 = 手册未载，但在厂商官方上位机/固件/第三方源码中出现
- ❓ = 仅为推测/待验证

> SCPI 语法约定（13 页 PDF §1.1）：大小写不敏感；大写字母是短格式的必需部分，
> 例如 `VOLT`/`VOLTAGE` 都合法，`VOL`/`VOLTAG` 非法；`[]` 内可省略，`{}` 内多选一，
> `<>` 为参数占位符。以下命令把可选部分也写出，实际可以只发短格式。

### 2.1 IEEE 488.2 强制命令

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `*IDN?` | 返回 `<厂商>,<型号>,<固件>,<硬件>,<SN>` 一行 | 设备识别 | ✅✅ 手册 §2.1 + lead 实测 + ET44.py + 官方上位机 + 固件格式串 |
| `*TRG` | 无返回数据（应答 `exec success`） | 产生一次触发（配合 `SYST:SOUR MAN/EXT`） | 🆕 13 页手册 §2.1 + 官方上位机 `*TRG` + 固件字符串 `*TRG` |

### 2.2 SCPI 系统版本

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `SYST:VERS?` | 返回 `1999.0` | 查询 SCPI 版本 | ✅ 手册 §2.2.1 |

### 2.3 测量速度 APERture

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `APERture {FAST\|MEDium\|SLOW}` | 无 | 设置速度模式；预设 SLOW | ✅✅ 手册 §2.3.1 + ET44.py `speed` + 官方上位机 `APERture FAST/MEDium/SLOW` + TC 定义 |
| `APERture?` | 返回 `{FAST\|MEDium\|SLOW}` | 查询当前速度 | ✅✅ 同上 |

速度对应采样率（ET44.py 文档注释）：FAST≈2 次/s，MEDium≈4 次/s，SLOW≈8 次/s
（原文："Corresponds to 2, 4 or 8 samples/second, respectively. Slower = better accuracy"）。

### 2.4 输出阻抗 OUTput

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `OUTP:RESistance {0\|1}` | 无 | 0 = 100 Ω，1 = 30 Ω | 🆕 13 页手册 §2.3.2 + ET44.py `impedance` + 官方上位机 |
| `OUTP:RESistance?` | 返回 `<NR1>`：`0`=100Ω、`1`=30Ω | 查询输出阻抗 | 🆕 同上（ET44.py 用整数映射） |

### 2.5 直流偏置 BIAS

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `BIAS:VOLTage:LEVel <n>` | 范围 0–1500，单位 mV，预设 0 | 设置 DC 偏置 | ✅✅ 手册 §2.3.3 + ET44.py `bias` + 官方上位机 `BIAS:VOLTage:LEVel ` + TC 定义 |
| `BIAS:VOLTage:LEVel?` | 返回 `<NR3>` | 查询偏置 | ✅✅ 同上 |
| 简写 | 手册示例里也写成 `BIAS:VOLTage 1500` | 短格式可用 | ✅ 手册示例 |

### 2.6 测试电平 VOLTage

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `VOLTage:LEVel <n>` | 范围 10–2000（手册），单位 mV，预设 1000 | 设置测试电平 | ✅✅ 手册 §2.3.4 + ET44.py `volt` + 官方上位机 `VOLTage:LEVel ` |
| `VOLTage:LEVel?` | 返回 `<NR3>`（mV） | 查询电平 | ✅✅ 同上 |

注意：**官方上位机对 ET44 系列的输入校验写的是 100–2000 mV**（字符串 `Input range:(100-2000)`），
而手册写 10–2000、ET44.py 也允许 10–2000。实测 ET4410 的 ET44.py 测试用例覆盖 100/300/1000/2000，
没测 10。**ET4510 是否真支持 10 mV 电平需实测**（频率是 10 Hz 起没问题）。
手册另注：用 `:CURRent[:LEVel]` 设置会返回错误号 -230（即不支持电流模式）。

### 2.7 频率 FREQuency

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `FREQ:CW <n>` | 范围 10–100000，单位 Hz，预设 1000；分辨率则取决于设置频率 | 设置测试频率 | ✅✅ 手册 §2.3.5 + 官方上位机 `FREQuency:CW ` + ET44.py 用短格式 `FREQ` |
| `FREQ:CW?` | 返回 `<NR3>`（Hz） | 查询频率 | ✅✅ 同上 |
| 各型号范围 | ET4501: 10–10000；ET4502: 10–20000；ET4510: 10–100000（1 Hz 步进） | | ✅ 官方上位机按型号做 10-10000/10-20000/10-100000 校验；ET44.py 的 `_freqrange` 表 |

### 2.8 功能 FUNCtion

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `FUNC:DEV:MODE {ON\|OFF}` | 无 | 开/关相对（Δ/偏差）测量模式 | ✅✅ 手册 §2.3.6 + ET44.py `rel` + 官方上位机 `FUNCtion:DEV:MODE ON/OFF` + TC 定义 |
| `FUNC:DEV:MODE?` | 返回 `{ON\|OFF}` | 查询 Δ 模式 | ✅✅ 同上 |
| `FUNC:IMP:A {AUTO\|R\|C\|L\|Z\|DCR\|ECAP}` | 无 | 设置主参数 | ✅✅ 手册 §2.3.6 + ET44.py `modeA` + 官方上位机 `FUNCtion:IMPedance:A?` + TC 定义 |
| `FUNC:IMP:A?` | 返回 `{AUTO\|R\|C\|L\|Z\|DCR\|ECAP}` | 查询主参数 | ✅✅ 同上 |
| `FUNC:IMP:B {X\|D\|Q\|THR\|ESR}` | 无 | 设置副参数；`THR` = 相位角（手写 θ） | ✅✅ 手册 §2.3.6 + ET44.py `modeB` + 官方上位机 + TC 定义 |
| `FUNC:IMP:B?` | 返回 `{X\|D\|Q\|THR\|ESR}` | 查询副参数 | ✅✅ 同上 |
| `FUNC:IMP:EQU {SER\|PAL}` | 无 | 串联/并联等效模型 | ✅✅ 手册 §2.3.6（写作 `SERial\|PALlel`，注意厂商把 parallel 拼成 "PALlel"）+ ET44.py + TC 定义 |
| `FUNC:IMP:EQU?` | 返回 `{SERial\|PALlel}` | 查询等效模型 | ✅✅ 同上（ET44.py 把 `PALLEL`→`PAR`、`SERIAL`→`SER`；`FUNC:IMP:EQU PAR` 会被拒，必须发 `PAL`） |
| `FUNC:IMP:RANG:AUTO {ON\|OFF\|1\|0}` | 无 | 自动量程开关；ON/1 为预设 | ✅✅ 手册 §2.3.6 + ET44.py `autorange` + 官方上位机 `FUNCtion:IMPedance:RANGe:AUTO ON/OFF` |
| `FUNC:IMP:RANG:AUTO?` | 返回 `<NR1>`（1/0） | 查询自动量程状态 | ✅✅ 同上 |
| `FUNC:COM {MAX\|MIN\|AVG\|OFF}` | 无 | 开/关最大/最小/平均记录 | 🆕 13 页手册 §2.3.6 + 官方上位机 `FUNCtion:COM MAX/MIN/AVG/OFF` + ET44.py `avg` |
| `FUNC:COM?` | 返回 `{MAX\|MIN\|AVG\|OFF}` | 查询记录模式 | 🆕 同上 |
| `FUNC:COMV?` | 返回 `<NR1>`（手册如此；实际应为测量值，待验证） | 查询 MAX/MIN/AVG 值；未开启时返回 `OFF` | 🆕 13 页手册 + 官方上位机 `FUNCtion:COMV?` + ET44.py `read_avg()` |

注意：`AUTO` 模式下不能设置 `FUNC:IMP:B` / `FUNC:IMP:EQU`（ET44.py README 明确："When set to AUTO,
you cannot set modeB or SerPar – the device will return an error"）。

### 2.9 校准/补偿 CORRection

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `CORR:EXEC` | 无（手册写 Query return `<NL>`，即空行） | 对所有频点执行开路/短路校准；仪器自动判断当前是开路还是短路，所以开路、短路各执行一次 | ✅✅ 手册 §2.3.7 + ET44.py `cal()` + 官方上位机 `CORRection:EXECute` + 固件字符串 `CORRECTION` |
| `CORR:OPEN[:EXEC]` / `CORR:SHOR[:EXEC]` | 旧版手册写 "The query returns `<NR1>`" | **只存在于 11 页旧版 PDF**：开路校准与短路校准分开的两条命令；13 页新版把它们合并成了自动判断的 `CORR:EXEC` | ⚠️ 旧版手册（11 页）§2.4.4；V6 固件命令表里只看到 `CORRECTION`/`EXECUTE`，没看到 `OPEN`/`SHOR` 命令名，推测新固件优先支持 `CORR:EXEC`，旧命令可能仍兼容，需实测 |

- 执行时面板显示 `CAL: OPEN 20` / `CAL: SHORT 20` 并倒数，完成时蜂鸣（手册 §4.7 图 4-10/4-11）。
- 自动判断逻辑：开路、短路、都不是 → 都不是时显示空白 + 两声提示音（手册 §4.7.2）。
- **没有**校准数据读取/写入、夹具类型选择、逐频点补偿查询等命令（见 §4）。

### 2.10 显示页 DISPlay

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `DISP:PAGE {MEASurement\|COMPset\|SYSTem}` | 无 | 切换显示页 | ✅✅ 手册 §2.3.9 + ET44.py `display` + 官方上位机 `DISPlay:PAGE MEASurement` |
| `DISP:PAGE?` | 返回 `{MEASurement\|COMPset\|SYSTem}` | 查询当前页 | ✅✅ 同上（ET44.py 把 `COMPSET`→`COMP`、`MEASUREMENT`→`MEAS`、`SYSTEM`/`STSTEM`→`SYS`） |

### 2.11 读取测量值 FETCh

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `FETC?`（= `FETCh?`） | 返回 `<NR3>,<NR3><NL>`，例 `1e-3, 0.1025` | 读当前主/副参数原始值（无单位、无模式标签） | ✅✅ 手册 §2.3.10 + lead 实测 `-141.742,229.775` + ET44.py + 韩国用户 |
| `FETCH:INT?` | 未知（推测返回带模式/单位的显示字符串） | **手册未载**；厂商官方上位机轮询用的就是这条 | 🔧 官方上位机 `LCR4X_ENG.exe`（字符串 `FETCH:INT?`，附近有单位解析串 `e-3/e-6/e-9/e-12`、`deg`、`cmd err`、`exec err`）；固件字符串区也出现 `FETCH` |

关于 `FETC?` 的返回格式，存在**固件版本差异**，务必容错解析：
- **V6.00.25xx 及以后（本机）**：两个纯数字，如 `-141.742,229.775`。三个独立证据：
  lead 实测、韩国 2cpu 论坛 ET4510 用户（"FETC? 返回无单位的 Ls[H]、X[Ω] 值"）、
  ET44.py `read()` 直接 `split(",")` 后 `float()`。
- **旧固件（2021 年 ET4401）**：TestController 定义作者记录为
  `value1mode, value1, value2mode, value2` 四段式，调试输出示例
  `fetc? ;; Ls,-816.80uH,¦È,-81.61deg`（`¦È` 是相位符号 θ 的乱码）。
  他的 `#askValuesReadFormat xsxs` 就是丢掉第 1、3 段，只取第 2、4 段。
- 建议：解析时用正则提取所有浮点数，若得到 2 个 → 正常；若得到 4 个 → 取第 2、4 个。
  另外 `DCR` 模式可能只返回 1 个值（ET43x 系列实测如此），ET4510 待验证。
- 过载/无测量时可能出现 `±1e+15` 之类的哨兵值（13 页 PDF 的通信示例截图就是
  `-1e+15, 1.08885e+10`，ET44.py 的 logger 示例也出现过 `-1e+15`、`-1e+18`）。
  **这是推断**，不是文档明文；驱动里应把 |值|≥1e15 视为 OVERLOAD/无效。

### 2.12 比较器 COMParator

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `COMP:STATe {ON\|OFF\|1\|0}` | 无 | 打开/关闭比较器（分选）功能，OFF/0 为预设 | ✅✅ 手册 §2.3.11 + 官方上位机 `COMParator:STATe ON/OFF` + ET44.py 未实现（README 标 "–"） |
| `COMP:STATe?` | 返回 `<NR1>` | 查询比较器状态 | ✅✅ 同上 |
| `COMP:TOLerance:BIN?` | 返回 `<NR1>` | 查询当前比较器 BIN 档位（仅比较器开启时有效） | ✅ 手册 §2.3.11 + 官方上位机 `COMParator:TOLerance:BIN?` |
| `COMP:TOLerance:NOMinal <n>` | 预设 0 | 设置比较器标称值（只在 COMP 设置界面可用） | ✅ 手册 + 官方上位机 |
| `COMP:TOLerance:NOMinal?` | 返回 `<NR3>` | 查询标称值 | ✅ 同上 |
| `COMP:TOLerance:RANGe:{1L\|1H\|2L\|2H\|3L\|3H} <v>` | v 为 -50～+50 的百分比；默认 +1% | 设置各档上下限 | ✅ 手册 §2.3.11 + 官方上位机（六条字符串） |
| `COMP:TOLerance:RANGe:{2ndL\|2ndH} <v>` | 值为"当前测量值"（第二参数上下限） | 设置副参数上下限 | ✅ 手册 + 官方上位机（`2ndL/2ndH`） |
| `COMP:TOLerance:RANGe:1L?` 等 | 返回 `<value>` | 查询各档限值（手册示例 `1L?` 返回 `-0.10`） | ✅ 同上 |

### 2.13 列表扫描 LIST（仅 13 页新版 PDF 有）

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `LIST:STATe {ON\|OFF\|1\|0}` | 无 | 开/关列表扫描；OFF/0 为预设 | 🆕 手册 §2.3.12 + 官方上位机 `LIST:STATe ON/OFF` |
| `LIST:STATe?` | 返回 `<NR1>` | 查询扫描状态 | 🆕 同上 |
| `LIST:MODE {STEP\|SEQuence}` | 无 | 步进/顺序扫描；SEQuence 为预设 | 🆕 手册 + 官方上位机 `LIST:MODE SEQUENCE/STEP` |
| `LIST:MODE?` | 返回 `{STEP\|SEQuence}` | 查询扫描模式 | 🆕 同上 |
| `LIST:PARAmeter <num>,<freq>,<limitlow>,<limithigh>` | num 0–6；freq 为支持的频点；limitlow/limithigh 为支持范围的上下限；`--` 表示该参数为空 | 设置某序号的扫描参数 | 🆕 手册 §2.3.12 + 官方上位机 `LIST:PARAmeter ` |
| `LIST:PARAmeter <num>?` | 返回 `<num>,<freq>,<limitlow>,<limithigh>,<test>,<compare>` | 查询第 num 条；`compare`：0=HIGH、1=LOW、2=IN | 🆕 手册；官方上位机里也有 `LIST:PARAmeter ` 字符串（读/写完整格式需抓包确认） |

- 手册参数表里还列了 `test`（实测值）与 `compare`（比较结果），但**写入语法只写了 4 个参数**，
  查询返回却是 6 个。这是文档自身的矛盾点。官方上位机写入时构造的字符串没有留下完整格式
  （需要实机抓包确认）。
- 前面板 LIST SET 页有 `FUNC: Cp-D | LIST: ON | Mode: Seq` 等（手册截图）。
- 列表扫描的逐点结果**没有独立的远程读取命令**；`LIST:PARAmeter <num>?` 里的 `test/compare`
  是唯一可能的结果回读途径；硬件结果走 Handler 接口（手册 §9.3）。
- 注意：DCR 模式下不能用 LIST（官方软件提示 "List function cannot be used in DC resistance mode"）；
  DCR 模式也不能用 AUTO 功能（"AUTO function cannot be used in DC resistance mode"）。

### 2.14 系统 SYSTem

| 命令 | 参数/返回 | 说明 | 状态/来源 |
|---|---|---|---|
| `SYST:BEEP[:IMMediate]` | 无 | 立即蜂鸣（即使蜂鸣已关也会响） | 🆕 手册 §2.3.13 + ET44.py `beep()` 用短格式 `SYST:BEEP` |
| `SYST:BEEP:STATe {ON\|OFF\|1\|0}` | 无 | 按键提示音开关，OFF/0 为预设 | 🆕 手册 + 官方上位机（发 `1`/`0`）+ TC 定义（`SYST:BEEP:STAT`） |
| `SYST:BEEP:STATe?` | 返回 `<NR1>` | 查询蜂鸣开关 | 🆕 同上 |
| `SYST:BEEP:PASS {LON\|SHO\|OFF}` | 无 | 合格提示音：长/短/关 | 🆕 手册 + 官方上位机 `...PASS LON/SHO/OFF` |
| `SYST:BEEP:PASS?` | 返回 `{LON\|SHO\|OFF}` | 查询合格音 | 🆕 同上 |
| `SYST:BEEP:FAIL {LON\|SHO\|OFF}` | 无 | 不合格提示音 | 🆕 手册 + 官方上位机 |
| `SYST:BEEP:FAIL?` | 返回 `{LON\|SHO\|OFF}` | 查询不合格音 | 🆕 同上 |
| `SYST:STARt {DEFAULT\|LAST}` | 无 | 开机参数：默认值/上次值 | 🆕 13 页手册 §2.3.13 + 官方上位机（发 `SYSTem:STARt 0`=Default、`1`=Last） |
| `SYST:STARt?` | 返回 `{DEFAULT\|LAST}` | 查询开机设置 | 🆕 同上 |
| `SYST:LOCal` | 无 | 回到本地操作（解锁面板） | ✅ 手册 + ET44.py `unlock()` + 官方上位机 + TC `#finalCmd` |
| `SYST:REMote` | 无 | 进入远程操作（锁面板） | ✅ 手册 + ET44.py `lock()` + 官方上位机 + TC 备注 |
| `SYST:SOURce {INT\|MAN\|EXT}` | 无 | 触发源：内部/手动/外部 | 🆕 13 页手册 §2.3.13 + ET44.py `trigger`（用 `SYSTEM:SOURCE`）+ 官方上位机 `SYSTem:SOUR MAN/INT/EXT` |
| `SYST:SOURce?` | 返回 `{INT\|MAN\|EXT}` | 查询触发源 | 🆕 同上 |

### 2.15 文档未载、但源码/固件里出现的命令（候选，需实测）

| 命令 | 说明 | 证据 | 置信度 |
|---|---|---|---|
| `FETCH:INT?` | 厂商官方上位机 `LCR4X_ENG.exe` 的轮询命令；附近代码有单位前缀 `e-3/e-6/e-9/e-12`、`deg`、`cmd err`、`exec err`，推测返回"带模式/单位的显示值"（类似旧固件 `FETC?` 的四段式） | 官方上位机字符串；ET44/45 固件字符串区有 `FETCH` | 中（60%） |
| `*ET?` | 官方上位机在 `*IDN?` 之后紧接着发 `*ET?`；语义未知（可能与型号/机型相关） | 官方上位机字符串 `*ET?`，位于 `*IDN?` 附近 | 中低（40%） |
| `*STB?` | 标准 IEEE488.2 状态字节查询；固件命令字符串区出现 `STB`（`STBPY`，尾部为机器码） | 固件字符串；官方上位机/驱动均未使用 | 低（30%） |
| `*KEY?` / 键盘锁相关 | 固件命令字符串区出现 `KEY` | 固件字符串 | 低（20%，可能只是内部状态名） |
| `DISP:PAGE COMP`（短格式） | 手册长格式 `COMPset`；ET44.py 实测发 `COMP` 可行 | ET44.py | 高（已实测于 ET4410） |

---

## 3. 数据格式与实现细节

### 3.1 数值类型（13 页 PDF §2 定义）

- NR1：整数，如 `123`
- NR2：定点小数，如 `12.3`
- NR3：浮点/科学计数，如 `12.3E+5`（实测 `FETC?` 返回 `-141.742,229.775`、文档示例 `1e-3, 0.1025`）
- NL：回车，整数 10
- 返回都是 ASCII 文本行；数值默认 SI 基本单位（H、F、Ω、度 deg、mV、Hz）。

### 3.2 单位与量纲

- `FETC?` **不返回单位**，需要配合 `FUNC:IMP:A?` / `FUNC:IMP:B?` 才能知道两个数是什么。
  AUTO 模式时仪器自动选主参数，但 SCPI 读不到"实际自动选了什么"（各驱动均如此抱怨）。
- `FUNC:IMP:EQU` 决定串联/并联模型（SER/PAL）；同一个元件 SER 与 PAL 下的等效值不同。
- 相位 `THR` 以**度**为单位（ET43x 实测；ET44.py 也当角度处理）。
- 显示单位前缀（p/n/u/m/k/M）是**面板显示**的概念；SCPI 返回的是 SI 基本单位数值。

### 3.3 采集/轮询建议（"连续采集"只能这么做）

仪器没有流式数据命令。做法：
1. `SYST:SOUR INT`（内部连续测量，默认）→ 仪器持续刷新测量结果；
2. 循环发 `FETC?`（或试 `FETCH:INT?`），每次读一行，把值记下来；
3. 间隔按速度档：FAST 档 2 次/s 左右，SLOW 档 8 次/s（ET44.py 注释）；实际轮询受串口
   9600 波特率限制（每行 ~30 字节 ≈ 30 ms，加上仪器处理，建议 ≥100–250 ms）。
4. 要保证"每次读数是最新一次测量"的严格同步：`SYST:SOUR MAN` + `*TRG` + `FETC?`（手册
   §5.2.5 说明 MAN/EXT 触发时按下 TOL% 或外部触发才更新结果；`*TRG` 就是软件触发）。
   这个组合在 ET4510 上未被公开验证，但文档与触发逻辑支持。

### 3.4 时序（可参考的保守值）

- TestController：`#readingDelay 2`（每次读后 2 s）、`#modeChangeDelay 4`（改模式后 4 s）
- ET44.py：默认 `delay=0`、`timeout=2000 ms`，但 `write()` 用 query 读应答（每条都同步）
- 实践建议：普通设置命令 50–100 ms；改频率/量程/模式 300–500 ms；校准 `CORR:EXEC` 等 3–10 s
  （面板 20 步倒数）。

---

## 4. 明确没找到 / 无法确认的内容

1. **官方用户手册里没有 SCPI 命令表**。ET45 手册（26 页，官网下载）第 10 节原文：
   "A Little. (If necessary, please contact the manufacturer to ask for it.)"。
   也就是说厂商故意不公开命令表，13 页/11 页 SCPI PDF 属于"向厂商索取"才会给的材料。
   另外 **11 页旧版 PDF 与 13 页新版 PDF 的命令集并不完全兼容**：旧版有
   `CORRection:OPEN` / `CORRection:SHORt`（分开的开路/短路校准），新版换成
   `CORRection:EXECute`（自动判断）；新版多出 `*TRG`、`OUTPut`、`FUNC:COM`、
   `LIST`、`BEEP:PASS/FAIL`、`STARt` 等。若目标机固件较老，可能返回 `cmd err`。
2. **官方中文版 SCPI 编程手册/协议**：没找到。厂商英文官网下载页只有英文 11 页协议；
   中文网站（如商品页）只有产品参数。
3. **显式量程设置命令**：文档只有 `FUNC:IMP:RANG:AUTO`（自动量程开关），**没有**设置具体量程档
   （如 4Ω/40Ω/…/10MΩ）的命令。TestController 定义作者也尝试过 `FUNC:IMP:RANG:VAL?`，
   注释写 "not working, cant seem to figure out correct SCPI command, the one in the manual does not work?"
   → 结论：**远程只能切自动量程，不能指定量程档**（或至少没有公开/发现的命令）。
4. **列表扫描逐点结果回读**：没有专门命令。`LIST:PARAmeter <num>?` 返回的 `test/compare`
   是唯一疑似结果字段，未验证；Handler 接口是硬件输出。
5. **夹具/补偿（fixture/compensation）**：只有 `CORR:EXEC`（开路/短路校准，自动判断）。
   没有夹具类型选择、补偿数据读写、单频点补偿、补偿开关状态查询等命令。
   （固件里有内部状态字符串 `FRONT_CORR`/`USER_CORR`/`REMOTE_CORR`，但**不是**可远程访问的 SCPI 命令，
   也没有对应的命令解析表条目——命令表里只有 `CORRECTION`/`EXECUTE`。）
6. **连续/流式采集命令**：没有。只能轮询 `FETC?`。
7. **错误队列/`*ESR?`/`*STB?`/`*CLS`/`*RST`/`*OPC?`**：13 页和 11 页 SCPI PDF 都**没有**定义
   （只有 `*IDN?`、`*TRG`）。固件里出现 `STB` 字样，但未验证。错误只能靠每次命令的
   `cmd err`/`exec err` 应答判断，没有错误码/错误消息表。
8. **`*IDN?` 的型号字段为什么要补空格**（`ET4510         `）：厂商没说明，各驱动都靠 strip 解决。
9. **一致性差异**：
   - `FUNC:IMP:A?` 返回 `ECAP`，但官方上位机的比较集合里既有 `ECAP` 也有 `ECA`（可能是显示缩写）；
   - `SYST:STARt` 手册参数是 `DEFAULT|LAST`，官方上位机发的是 `0|1`，两种写法可能都行或只认数值；
   - `SYST:BEEP:STATe` 手册参数 `ON|OFF|1|0`，官方上位机发 `1`/`0`；
   - `VOLTage:LEVel` 上下限手册 10–2000 mV、官方上位机校验 100–2000 mV；
   - `LIST:PARAmeter` 写入 4 参数 vs 查询返回 6 字段。
   这些都要上机实测确认。
10. **LabVIEW / NI 仪器驱动**：没找到任何 ET4510 的 LabVIEW 驱动或 IVI 驱动。
11. **Gitee**：用 Gitee REST API 搜 `ET4510` 返回空数组；GitHub 代码搜索（未登录）也只找到
    `philpagel/ET44.py` 一个相关仓库（另有 `ET54.py` 是电子负载，`et43` 是手持 ET43x 系列）。
12. **ET4510 的上位机软件官方下载链接**：厂商英文官网下载页没有 LCR 上位机，
    只有 SCPI 协议和手册。厂商上位机 `LCR4X_ENG.exe` 是 EEVblog 用户 james38 从
    厂商提供的更新包里提取的（2020-03 版），本次从 EEVblog 附件下载成功。
13. **13 页新版 SCPI PDF 的官方出处**：只能确认它来自 `philpagel/ET44.py` 仓库的
    `documents/` 目录（作者在 2025-10-28 的 commit "Replace SCPI manual with newer version"
    中用它替换了旧版），PDF 元数据（WPS 制作、标题"ET35数字电桥SCPI通讯协议"、
    创建 2023-03-06）与旧版同源，但**厂商官网下载页并未提供这个 13 页版**（只有 11 页版）。
    因此 13 页版的"官方性"是间接证据，不是直接下载页证据。

---

## 5. 资料清单（找到的每一份资料）

可信度：**A** = 厂商原始文件/官方软件；**B** = 厂商支持流出、第三方仓库转载的原始 PDF；
**C** = 社区实测代码/论坛实测；**D** = 仅辅助信息（商品页、参数页）。

| # | 标题 | URL | 下载 | 本地路径 | 可信度 | 说明 |
|---|---|---|---|---|---|---|
| 1 | ET45 desktop LCR meter User's Manual（英文，26 页，含 ET4510/4502/4501） | https://www.easttester-cn.com/uploads/ET45-series-LCR-Meter-User-Manual-.pdf | ✅ | `docs/manuals/01_ET45-series-LCR-Meter-User-Manual_official.pdf` | A | 官网下载页提供。接口/校准/列表扫描/Handler 等说明齐全；第 10 节 SCPI 只有一句话，**无命令表**。PDF 元数据标题是沿用的"ET43手持式LCR数字电桥"（模板残留） |
| 2 | ET44 Series lcr meter user manual（25 页，官网下载页版本） | https://www.easttester-cn.com/uploads/ET44-Series-lcr-meter-user-manual-.pdf | ✅ | `docs/manuals/02a_ET44-Series-lcr-meter-user-manual_official-downloadpage.pdf` | A | 与 #1 同系列，SCPI 章节同样只有一句话。ET44 系列与 ET45 共用协议 |
| 3 | ET44 Benchtop LCR METER User Manual（24 页，另一 URL 版本） | http://www.easttester-cn.com/uploads/ET44-Benchtop-LCR-METER-for-Component-Measurement-User-Manual.pdf | ✅ | `docs/manuals/02b_ET44-Benchtop-LCR-METER-User-Manual_alt-url.pdf` | A | 官网另一路径的 ET44 手册（版本不同，内容大同小异） |
| 4 | Benchtop LCR Meter SCPI Communication Protocol（13 页，ET44/ET45 系列，2023-03-06 版） | 来源：从 https://github.com/philpagel/ET44.py 仓库 `git clone` 得到 `documents/20230306_ET44_ET45_SCPI_.pdf`；raw 链接 https://github.com/philpagel/ET44.py/raw/main/documents/20230306_ET44_ET45_SCPI_.pdf （详见 §9.1） | ✅ | `docs/manuals/03_ET44_ET45_SCPI_20230306_13pages_newer.pdf`；文本 `docs/manuals/extracted/03_SCPI_20230306_text.txt` | B+（内容为厂商文档，但出处是第三方仓库） | **本报告命令表的主依据**。含 OUTPut、LIST、COMP 完整子系统、`*TRG`、SYST 全部命令；通信示例明确 9600、帧尾 0A |
| 5 | ET44ET45_scpi protocol（11 页，厂商官网下载页版本，2023-04 修订） | https://www.easttester-cn.com/uploads/et44et45_scpi-protocol2023.pdf | ✅ | `docs/manuals/04_ET44_ET45_scpi-protocol2023_11pages_official-site.pdf`；文本 `extracted/04_SCPI_2023_official-site_text.txt` | A | 官网提供的正式下载版。**缺** OUTPut、LIST、`*TRG`、FUNC:COM、BEEPer:PASS/FAIL、STARt、SOURce 等，其余与 #4 一致 |
| 6 | ET44ET45_SCPI protocol（11 页，2020 修订，EEVblog 附件 attach=1818244） | https://www.eevblog.com/forum/testgear/east-tester-et4410-desktop-lcr-meter/?action=dlattach;attach=1818244（帖子 https://www.eevblog.com/forum/testgear/east-tester-et4410-desktop-lcr-meter/msg4939636/ ） | ✅ | `docs/manuals/05_ET44ET45_SCPI-protocol_2020rev_eevblog-attachment.pdf` | A-（厂商文档，论坛用户 Martin72 从厂商处获得） | 比 #5 更旧，作为版本沿革证据保留 |
| 7 | philpagel/ET44.py（Python SCPI 驱动，支持 ET4401/02/10/4501/02/10；实测 ET4410） | https://github.com/philpagel/ET44.py | ✅ git clone | 证据副本：`docs/research/evidence/ET44.py_instrument.py.txt`、`ET44.py_README.md`；完整仓库在 `/mnt/AI蹦迪区/tmp/20261208-lcr-research/ET44.py/` | C+（代码实测，命令字符串来自手册） | 命令用法（`FUNC:IMP:A C`、`FREQ 1000`、`SYST:REM` 等）与应答处理（`exec success`/`cmd err`）的直接依据。仓库里还有 3 个 ET44 固件 hex（含**与目标机同版本**的 V6.00.2522.079）和 13 页 SCPI PDF |
| 8 | TestController 设备定义 `East Tester ET4xxx.txt`（作者 TheDefpom，实测 ET4401，2021 初版/2025 更新） | 下载包 https://lygte-info.dk/pic/Projects/TestController/TestController.zip ，路径 `Devices/East Tester ET4xxx.txt`；讨论帖 https://www.eevblog.com/forum/testgear/program-that-can-log-from-many-multimeters/ | ✅ 下载并解压 | `docs/research/evidence/TestController_EastTester_ET4xxx_definition.txt` | C+ | 独立实测实现。含 `FREQuency:CW`、`FUNC:IMP:A/B/EQU`、`BIAS:VOLT:LEV`、`APER`、`SYST:BEEP:STAT`、`FUNC:DEV:MODE`、`SYST:REM/LOC`、`FETC?` 的解析方式；并记录"多条命令只执行第一条"、`SYST:LOC` 有时不生效、`FUNC:IMP:RANG:VAL?` 不通等重要坑 |
| 9 | 厂商官方上位机 LCR4X_ENG.exe（2020-03 版，EEVblog 附件 attach=2278309） | https://www.eevblog.com/forum/testgear/east-tester-et4410-desktop-lcr-meter/?action=dlattach;attach=2278309 | ✅ | 字符串提取：`docs/research/evidence/LCR4X_ENG_scpi_strings.txt`；原始 exe 在 `/mnt/AI蹦迪区/tmp/20261208-lcr-research/LCR4X/LCR4X_ENG.exe` | A（官方软件行为） | 里面完整出现所有命令字符串（长格式），**额外出现** `FETCH:INT?`、`*ET?`；还含按型号校验的频率/电平范围、比较器/LIST 操作等，是命令与参数格式的最强旁证 |
| 10 | 固件 `ET44_V6.00.2522.079.hex` | https://github.com/philpagel/ET44.py/blob/main/tools/fwupdater/images/ET44_V6.00.2522.079.hex | ✅ | 字符串提取：`docs/research/evidence/firmware_V6.00.2522.079_scpi_strings.txt`；二进制在 `/mnt/AI蹦迪区/tmp/20261208-lcr-research/fw_2522.079.bin` | A-（厂商固件） | 固件版本号与目标机 `*IDN?` 完全一致。命令解析表字符串、`cmd err`/`exec err`/`exec success`、`*IDN?` 格式串 `%s,%s,%s,%s,%s`、波特率选项表等均可从中提取；可辨认的命令名与 13 页 PDF 吻合；LIST/COMP/OUTP 等命令名在反汇编字符串里只能部分辨认（命令名与机器码字节交织，`strings` 提取不完整），但能看到 LIST/COMPARATOR/OUTPUT/APERTURE 等子系统名。除 `FETCH:INT?`、`*ET?` 外，未发现文档之外的额外命令子系统 |
| 11 | EEVblog 主帖：East Tester ET4410&ET4510 Desktop LCR Meter（35 页，20 万+ 浏览） | https://www.eevblog.com/forum/testgear/east-tester-et4410-desktop-lcr-meter/ | ✅ 相关楼层 | 引用在正文 | C | 实测经验：9600 8N1、`\r\n`、默认波特率、`SYST:LOC` 问题、厂商提供 SCPI 命令表、固件升级方式、`*IDN?` 字段顺序实测、LIST 扫描 bug 等 |
| 12 | 韩国 2cpu 论坛帖：ET4510 LCR + Python 扫频（2026-10-23） | https://www.2cpu.co.kr/hojak/12526 | ✅ 已抓取正文 | 引用在正文 | C | ET4510 用户实测：USB CDC 非 USBTMC、pyserial+SCPI；**确认可用命令 4 条**：`*IDN?`、`FREQ`（设频）、`FREQ?`、`FETC?`；`FETC?` 返回无单位的 Ls[H]、X[Ω] 两个值 |
| 13 | BenchMesh 仪器定义页（East Tester ET44/ET45，基于 13 页 PDF 编写） | https://benchmesh.online/instruments/easttester_et44/et4510 | ✅ | 引用在正文 | C-（文档转写，未实测 ET4510） | 明确来源为 "ET44_ET45_SCPI_20230306.pdf pages 2 (serial), 3-11 (commands)"；给出 9600 8N1；自述"ET4510 尚未被任何人实机确认" |
| 14 | et43（PyPI，EastTester ET43x 手持系列驱动）文档中的 ET44x/ET45x 差异说明 | https://pypi.org/project/et43/ | ✅ JSON API | 引用在正文 | C（ET43x 实测，ET44x/45x 未测） | 佐证：默认波特率 9600、`FUNC:IMP:RANGe:AUTO ON\|OFF`、`THR`、`PAL` 拼写、本地模式不应答/远程模式有 `exec success`、`FETCH?` 返回两个值而旧 PDF 写四个 |
| 15 | 厂商官网下载页（含 ET45 手册、ET44 手册、ET44ET45 SCPI 协议、ET43 SCPI 协议） | https://www.easttester-cn.com/download/ | ✅ | — | A | 官方资料入口；**只提供 11 页 SCPI 协议** |
| 16 | 厂商官网产品页（ET44/ET45 LCR） | https://www.easttester-cn.com/digital-lcr-meter-benchtophandheld/ | ✅（附页） | — | D | 产品参数：频率 10Hz–100kHz、电平 10–2000mV、支持 SCPI、USB/RS232/Handler/GPIB 选配 |
| 17 | manualslib：EAST TESTER ET4510 USER MANUAL（英文/中文混合） | https://www.manualslib.com/manual/3862524/East-Tester-Et4510.html | ⚠️ 未下载（页面可读） | — | D | 内容与 #1 相同（ET4501/4502/4510 手册），无 SCPI 命令表 |
| 18 | 中文论坛/电商页（mydigit、chem17、xtester、szjunhui 等） | 多个 | ⚠️ 仅浏览 | — | D | 只提供产品参数与"支持 SCPI"字样；其中 mydigit 帖提到"中创官网没有提供资料，我从胜利官网下了些，通用的"——说明国内资料也稀缺 |
| 19 | Gitee 搜索 `ET4510` | https://gitee.com/api/v5/search/repositories?q=ET4510 | ✅ 返回空 | — | — | **无结果**（无 Gitee 项目） |
| 20 | GitHub 搜索 `easttester` / `ET4510` 仓库 | GitHub API | ✅ | — | — | 只有 `philpagel/ET44.py` 相关（`ET54.py` 是电子负载、`et43` 是手持系列），**没有 ET4510 专用上位机/LabVIEW 驱动** |

---

## 6. 建议的上机验证顺序

（配套清单见 `docs/research/command-candidates.txt`，一行一条查询命令，按可能性排序）

1. **确认身份与版本**：`*IDN?`、`SYST:VERS?`
2. **确认读值**：`FETC?`（记录返回格式与字段数）；再试 `FETCH:INT?`（重点：是否返回带模式/单位
   的 4 段文本）。分别在 C/L/R/Z、DCR、ECAP 模式下各试一次。
3. **确认设置项查询**（只读，安全）：`FUNC:IMP:A?`、`FUNC:IMP:B?`、`FUNC:IMP:EQU?`、
   `FUNC:IMP:RANG:AUTO?`、`FREQ:CW?`、`VOLT:LEV?`、`BIAS:VOLT:LEV?`、`APER?`、`OUTP:RES?`、
   `FUNC:DEV:MODE?`、`DISP:PAGE?`、`SYST:SOUR?`、`FUNC:COM?`、`FUNC:COMV?`
4. **确认设置项写入 + 回读**（每条单独发，读应答，再发 `?` 回读）：
   `FUNC:IMP:A C`、`FUNC:IMP:B ESR`、`FUNC:IMP:EQU SER`、`FREQ:CW 1000`、`VOLT:LEV 1000`、
   `BIAS:VOLT:LEV 0`、`APER MED`、`OUTP:RES 0`、`FUNC:DEV:MODE OFF`、`SYST:SOUR INT`、
   `SYST:BEEP:STAT 1`、`DISP:PAGE MEAS`
5. **触发链路**：`SYST:SOUR MAN` → `*TRG` → `FETC?`（看是否每次触发后才更新）
6. **校准**：`CORR:EXEC`（先开路 → 再短路；观察面板 CAL 倒数与完成提示音）
7. **比较器 / 列表扫描**（风险低但可能返回 `cmd err` 或触发面板状态切换）：
   `COMP:STAT?`、`COMP:TOL:BIN?`、`COMP:TOL:NOM?`、`COMP:TOL:RANG:1L?`、`LIST:STAT?`、
   `LIST:MODE?`、`LIST:PARA 0?`、`OUTP:RES?`
8. **远程/本地**：`SYST:REM`（看面板是否锁）→ 再 `SYST:LOC`
9. **记录每条命令的原始应答**（含 `exec success`/`cmd err`/`exec err`），形成该机的 truth table。
10. 把验证结果回填本目录，并据此（而不是凭猜测）生成 MCP 工具的命令表。

### 特别注意的坑

- **不要用 `;` 串联命令**（只执行第一条）。
- **每条命令必须读走应答**，否则串口缓冲错位（这是所有第三方驱动的共同实现方式）。
- 型号字段/字符串可能带尾随空格，解析前 strip。
- `FETC?` 字段数随固件版本变化，用正则容错。
- 若回 `cmd err`：先确认拼写/短格式（`FETC?` 可以，`FET?` 不行），再确认该机固件是否支持
  该子系统（LIST/OUTP 只在 13 页新版文档，老固件可能没有）。
- 进远程模式后前面板按键失效，测试完记得 `SYST:LOC` 或断电重启恢复。

---

## 7. 最可信来源与准确性评估（结论）

- **最可信的命令集来源**：13 页《Benchtop LCR Meter SCPI Communication Protocol》
  （`20230306_ET44_ET45_SCPI_.pdf`）。其正确性由三重独立证据支撑：
  ① 固件 `V6.00.2522.079`（与目标机同版本）里可辨认的命令名/状态字符串与之一致；
  ② ET44.py（实测 ET4410）与 TestController 定义（实测 ET4401）用其中的命令跑通；
  ③ 厂商官方上位机 `LCR4X_ENG.exe` 里逐字出现同样的命令字符串。
  11 页官网版是它的旧版（缺 LIST/OUTP 等），仍可用但不要作为全集依据。
- **准确率估计**：
  - 查询类命令（`*IDN?`、`FETC?`、`FUNC:IMP:A?` 等）：约 **95%**（名称/参数格式有手册+固件+驱动三重证据；
    仅返回格式（字段数、DCR 单值、过载哨兵值）有一定版本不确定性）。
  - 设置类命令：约 **90%**（同样是手册+官方软件证据；个别参数值/上下限有出入，如 VOLT 10mV）。
  - `COMParator` / `LIST` / `OUTPut` 子系统：约 **70%**（13 页文档 + 官方软件有，
    但两个第三方驱动都未实现，且老固件可能返回 `cmd err`；`LIST:PARAmeter` 写入参数个数文档自相矛盾）。
  - 未文档化命令 `FETCH:INT?`：约 60%（官方上位机在用，语义/返回格式未验证）；
    `*ET?`：约 40%（只在官方上位机出现一次，未知语义）。
- **还缺什么**：
  1. 本机的实测 truth table（最关键——所有"返回值格式"的疑问只有上机才能最终确认）；
  2. 显式量程设置命令与列表扫描结果读取命令（很可能根本不存在）；
  3. 夹具/补偿的更多控制（很可能根本不存在）；
  4. 官方中文版编程手册（若有，可补全错误码/边界条件）；
  5. `FETCH:INT?` 与 `*ET?` 的真实语义；
  6. 老固件（V1–V5）与 V6 固件 `FETC?` 格式差异的正式说明（目前只有 TestController 2021 年的观察）。

---

## 8. 可复现的原始材料与脚本

- 工作目录（临时，按全局规则放在 AI蹦迪区）：
  `/mnt/AI蹦迪区/tmp/20261208-lcr-research/`
  - `ET44.py/`：`git clone https://github.com/philpagel/ET44.py.git`（含固件 hex、13 页 SCPI PDF）
  - `fw_2522.079.bin` 等：由 `hex2bin.py`（本目录内，支持 Intel HEX 扩展地址记录）从固件 hex 转换
  - `scpi.txt` / `scpi_old.txt` / `manual.txt` / `et44manual.txt`：`pdftotext -layout` 提取
  - `TC/Devices/East Tester ET4xxx.txt`：从 `TestController.zip` 解压（https://lygte-info.dk/pic/Projects/TestController/TestController.zip）
  - `LCR4X/LCR4X_ENG.exe`：EEVblog 附件 attach=2278309（官方上位机）
  - `page3-03.png`、`page4-04.png`：13 页 PDF 的通信示例页渲染图（用于核对 9600/帧尾 0A/`FETCH?` 应答示例）
- 证据/摘录文件已复制到 `docs/research/evidence/`（见该目录下 README.md 的说明）。


---

## 9. 收尾补充（2026-12-08 15:07，按 lead 要求）

### 9.1 主 PDF 的来源 URL 与本地文件映射

| 本地文件 | 来源 URL | 获取方式 | 说明 |
|---|---|---|---|
| `docs/manuals/03_ET44_ET45_SCPI_20230306_13pages_newer.pdf` | `https://github.com/philpagel/ET44.py/raw/main/documents/20230306_ET44_ET45_SCPI_.pdf`（仓库页：`https://github.com/philpagel/ET44.py/blob/main/documents/20230306_ET44_ET45_SCPI_.pdf`） | `git clone https://github.com/philpagel/ET44.py.git` 后从 `documents/` 取得（**不是** easttester 官网直接下载；官网只提供 11 页版） | 即 lead 所说的 `20230306_ET44_ET45_SCPI_.pdf`（13 页，主命令集依据）。为兼容旧引用，`docs/manuals/` 下已保留同名副本 `20230306_ET44_ET45_SCPI_.pdf`，内容相同（sha256 一致） |
| `docs/manuals/01_ET45-series-LCR-Meter-User-Manual_official.pdf` | `https://www.easttester-cn.com/uploads/ET45-series-LCR-Meter-User-Manual-.pdf` | 直接 HTTP 下载（HTTP 200，4,741,602 字节） | 官网下载页 `https://www.easttester-cn.com/download/` 中的 "ET45 series LCR Meter Use Manual"。为兼容旧引用，保留同名副本 `docs/manuals/ET45-series-LCR-Meter-User-Manual.pdf` |

- 13 页版 PDF 元数据：Title=`ET35数字电桥SCPI通讯协议`，Creator=WPS 文字，CreationDate=2023-03-06，Pages=13，大小 188,070 字节。
- 11 页官网版 PDF（`04_...`）元数据：CreationDate=2019-06-06，ModDate=2023-04-06，Pages=11，大小 246,844 字节，md5=`615074ff3a285c48dcd0302035f73345`（与 ET44.py 仓库旧版 pdf 相同）。
- ET45 用户手册 PDF 元数据：Pages=26，Title（模板残留）=`ET43手持式LCR数字电桥`。

### 9.2 13 页版 PDF 的页码 ↔ 章节映射（已逐页确认）

> 下表的"PDF 页"是文件物理页（封面=1）；"印刷页"是页脚印刷页码。

| PDF 页 | 印刷页 | 章节/内容 |
|---|---|---|
| 1 | — | 封面：Benchtop LCR Meter SCPI Communication Protocol |
| 2 | I | Catalog（目录） |
| 3 | 1 | §1 SCPI Command Syntax、§1.1 Grammer Conventions |
| 4 | 2 | §1.2 Command Separator、§1.3 Communication Sample（9600 8N1、帧尾 0x0A、`FETCH?` 收发示例）、§2 Command Set 开头 |
| 5 | 3 | §2.1 IEEE488.2 Mandatory Command（`*IDN?`、`*TRG`）、§2.2.1 `SYSTem:VERSion?`、§2.3.1 APERture |
| 6 | 4 | §2.3.1 APERture（续）、§2.3.2 OUTput、§2.3.3 BIAS |
| 7 | 5 | §2.3.4 VOLTage、§2.3.5 FREQuency、§2.3.6 FUNCtion 开头 |
| 8 | 6 | §2.3.6 FUNCtion（续）：`FUNC:DEV:MODE`、`FUNC:IMP:A`、`:B`、`:EQU` |
| 9 | 7 | §2.3.6 续（`RANGe:AUTO`、`COM`、`COMValue`）、§2.3.7 CORRection、§2.3.9 DISPlay |
| 10 | 8 | §2.3.9 DISPlay 续、§2.3.10 FETCh、§2.3.11 COMParator 开头 |
| 11 | 9 | §2.3.11 COMParator 续（`TOLerance:*`）、§2.3.12 LIST 开头 |
| 12 | 10 | §2.3.12 LIST（`STATe`/`MODE`/`PARAmeter`）、§2.3.13 SYSTem 开头 |
| 13 | 11 | §2.3.13 SYSTem 续（BEEPer PASS/FAIL、STARt、LOCal、REMote、SOURce） |

### 9.3 真机实测结论 vs 手册/PDF：可能冲突或需要留意的点

> （按 lead 已知实测：`*IDN?` 正常；`FETC?` 返回两个逗号分隔浮点数；未知命令回 `cmd err`。）

1. **写命令是否真的有应答**：PDF §2 明确说 "Command Syntax"（不带 `?` 的）"does not require an answer, and the instrument only needs to execute the corresponding action"，
   但固件里存在 `exec success` 字符串，ET44.py 也是发一条读一条并期望 `exec success`。真机上如果写命令**只在出错时才回 `cmd err`、成功时静默**，
   那么"发命令→读一行"的实现会在成功时超时/读到空；请实测确认（这点影响核心库的发送函数）。
2. **行结束符**：PDF §1.3 说指令帧尾是 `0A`（LF），响应"Using carriage return to return"（CR）；
   ET44.py/EEVblog 用 `\r\n`（收发都是）。若真机响应是 `\n` 或 `\r\n`，读超时/解析行为不同，需以实测为准。
3. **`FETC?` 返回格式/精度**：PDF 写 `<NR3>,<NR3>`，示例 `1e-3, 0.1025`；真机实测 `-141.742,229.775`（定点 3 位小数、6 位有效数字，非科学计数法）。
   两者都可能是 NR3，但**解析不要假定科学计数法**，要同时接受 `-141.742` 和 `1e-3`。
4. **`FETC?` 字段数**：PDF/13 页文档写 2 个值；旧固件（TestController 2021 记录）是 4 段（模式,值,模式,值）。
   若真机某些模式（如 DCR）只回 1 个值，也会与 PDF 不符——建议实测各模式字段数。
5. **电平下限**：PDF 写 `VOLTage:LEVel` 10–2000 mV；厂商官方上位机对 ET44 系列校验的是 100–2000 mV；ET44.py 测试用例只测 100–2000。
   真机 10–99 mV 是否接受需实测。
6. **`SYST:STARt` 参数**：PDF 写 `{DEFAULT|LAST}`；官方上位机实际发的是 `SYSTem:STARt 0` / `1`。真机可能只认数值。
7. **`BIAS:VOLTage` 简写**：PDF 有两种写法（`BIAS:VOLTage:LEVel` 与示例 `BIAS:VOLTage 1500`），真机是否接受简写需实测。
8. **`CORR:EXEC` vs `CORR:OPEN`/`CORR:SHOR`**：13 页版只有 `CORR:EXEC`（自动判断开路/短路）；11 页旧版有 `CORRection:OPEN` / `CORRection:SHORt` 两条分开的命令。
   真机固件到底认哪条需实测（13 页版是 2023 文档，固件 V6 是 2024，大概率认 `CORR:EXEC`）。
9. **`*TRG` / `LIST` / `OUTPut` / `FUNC:COM` 是否支持**：这些只在 13 页新版 PDF 出现，11 页官网版没有。
   如果真机对这些回 `cmd err`，说明固件实现的是旧命令集——请把每条的实际返回记录下来。
10. **`DISP:PAGE` 短格式**：PDF 写 `MEASurement|COMPset|SYSTem`；ET44.py 实测发 `COMP`、`SYST` 也能工作（短格式）。真机按短格式即可。
11. **`FUNC:IMP:EQU` 拼写**：仪器接受 `SER`/`PAL`（注意厂商把 parallel 拼成 `PALlel`）；发 `PAR` 会被拒——PDF 参数表写的是 `PALlel`，别按标准 SCPI 写 `PARallel`。
12. **`FUNC:IMP:B` 相位名**：PDF/真机返回 `THR`（不是 `THETA`）；ET44.py 内部把 `THETA` 映射为 `THR`。若核心库直接发 `THETA` 可能被拒（官方上位机/驱动均用 `THR`）。
13. **`AUTO` 主参数模式的限制**：PDF 没写，但 ET44.py README 明确"设成 AUTO 后不能设 `FUNC:IMP:B`/`FUNC:IMP:EQU`，否则仪器报错"。真机若在 AUTO 下设置副参数回 `exec err`，属预期。
14. **`FUNC:IMPedance:RANGe:AUTO?` 返回**：PDF 说返回 `<NR1>`（0/1）；ET44.py 直接当字符串返回。真机可能是 `1`/`0`，注意别按 `ON`/`OFF` 解析。
15. **量程**：PDF 只有自动量程开关，没有设置具体量程档的命令（`FUNC:IMP:RANG:VAL?` 在 TestController 实测不通）；如果真机实测有别的写法，请补充到本文件。
16. **通信配置基线**：PDF 通信示例固定 9600；真机是可配置的（固件字符串表 1200–115200，默认 9600）。若 lead 的实测波特率不是 9600，请以真机为准记录。

以上如果与 lead 的真机实测结果冲突，**一律以真机实测为准**，本文件保留手册原文的差异说明。
