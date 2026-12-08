# ET4510 远程控制协议（真机实测版）

本文是 **East Tester ET4510（ET44/ET45 系列）LCR 数字电桥** SCPI 方言的权威参考。
内容以 **ET4510 真机（固件 `V6.00.2522.079`，硬件 `V1.14.2437.010`）** 实测为准；
官方手册/SCPI 协议 PDF 与真机不一致的地方单独列在[第 12 节](#12-手册-vs-真机差异)。

- 仪器：East Tester ET4510，厂商字段为 `ZC`（杭州中创）。
- `*IDN?` 实测：
  `ZC,ET4510         ,V6.00.2522.079,V1.14.2437.010,10772639009`
  （型号字段右侧补空格，解析时务必 `trim`）。
- 研究过程与原始证据见 [`docs/research/manual-notes.md`](research/manual-notes.md)。

---

## 1. 物理接口

### 1.1 USB（CDC-ACM 虚拟串口）

- 仪器通过 STM32 USB CDC 呈现为串口设备，VID:PID **`0483:5740`**。
- Linux 上通常是 `/dev/ttyACM0`（以 `lsusb` / `dmesg` 为准）。
- **不是 USBTMC**，不能用 VISA 的 USBTMC 后端；用普通串口 / pyserial / `serialport` 打开。
- CDC-ACM 链路**波特率无意义**；本项目按 RS232 的默认值配置 9600 8N1 以保持兼容。

### 1.2 RS232

- DB9 孔座：pin 3 = TXD，pin 2 = RXD，pin 5 = GND（简化的 RS232 子集，无硬件流控）。
- 官方 SCPI 协议规定的参数：**9600 baud、8 数据位、1 停止位、无校验、无硬件流控**。
- 官方协议示例的指令帧尾为 `0x0A`（LF）；实测**发送 `\r\n` 最稳妥**，固件也接受裸 `\n`。

### 1.3 本项目的链路封装

| transport | 语法 | 说明 |
|---|---|---|
| 串口 | `serial:/dev/ttyACM0` | 本机串口 / CDC |
| TCP 桥 | `tcp://host:port` | ser2net、socat 转发的字节流 |
| HTTP 透传 | `http://host:port` | 把单次 SCPI 往返 POST 给正在运行的 `lcr-gui`（`/api/v1/scpi`），用于多进程共享同一串口 |
| SSH | `ssh://user@host[/dev/ttyACM0]` | 通过 `ssh … socat - /dev/ttyACM0,raw,echo=0` 转发；远端只需 `socat` |
| 模拟器 | `sim:` / `sim:<seed>` | 内置行为级模拟器 |

HTTP 透传的报文格式：

```json
// POST /api/v1/scpi
{"command": ":FETC?"}
// → 200
{"ok": true, "hex": "2d...,0d0a", "text": "-133976,21.326\r\n", "elapsed_ms": 1.8}
```

`hex` 是**完整的原始回复字节**（含行结束符），因此可以无损拿到 GBK 面板串。以 `lcr-gui --read-only` 启动时该端点返回 403。

> 注：各二进制的 `--help` 文本目前仍只列出 4 种链路（未含 `http://`），但 `TransportSpec` 解析器已支持上表全部 5 种写法。

---

## 2. 帧格式与应答语义

### 2.1 结束符

- 命令：`<ASCII 命令>\r\n`（固件也接受 `\n`）。
- 回复：一行 ASCII/GBK 文本，以 `\r\n` 结束（实现按 `\n` 分帧，`\r` 会被裁剪）。
- 命令与参数之间用空格；参数之间用逗号（如 `:LIST:PARA 0,1000,--,--`）。

### 2.2 应答分类

| 原始回复（去掉 `\r\n` 后） | 含义 | 客户端处理 |
|---|---|---|
| `exec success` | 设置命令执行成功 | 正常 |
| `cmd err` | 固件不认识该命令（拼写错、命令不存在） | 视为 "Unsupported" |
| `exec err` | 命令存在但拒绝执行（参数越界、缺少查询形式、状态不允许） | 视为 "Execution" 错误 |
| 数值/枚举/字符串 | 查询结果 | 按命令解析 |

注意：

- **每条命令都会回一行**，包括不带 `?` 的设置命令。发完命令必须读走应答，否则下一条命令的回复会错位。
- 单条命令超时（默认 1500 ms）后库会 `drain` 掉可能迟到的回复，再返回超时错误，避免串口错位。
- 没有错误队列、没有 `*ESR?`/`*OPC?`/`*CLS`；错误定位只能靠逐条命令的 `cmd err`/`exec err`。

### 2.3 超时与重连（本项目默认值）

| 项 | 默认 | 说明 |
|---|---|---|
| 单条命令超时 | 1500 ms | `--timeout-ms` 可调；健康链路一次往返约 2 ms |
| 后台轮询间隔 | MCP 100 ms / GUI 120 ms | 数据按测量周期更新，轮询更快没有收益 |
| 全量状态刷新 | 3000 ms | 约 20+ 条查询，期间不阻塞读数 |
| 连续失败重连 | 每 5 次失败 | 串口重新打开 / SSH 子进程重建 |

---

## 3. 命令总表

标记说明：✅ 真机验证；⚠️ 已实现未在真机执行；❌ 固件不存在；📄 仅手册描述。

### 3.1 识别与状态

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `*IDN?` | 查询 | `<厂商>,<型号>,<固件>,<硬件>,<序列号>` | ✅ |
| `*STB?` | 查询 | 状态 token，例如 `DO_MEASURE`；固件字符串还包括 `USER_CORR`、`REMOTE_CORR`、`FRONT_CORR` | ✅ |
| `*TRG` | 设置 | `exec success`；仅在触发源为 `MAN`/`EXT` 时需要 | ✅ |
| `:SYST:VERS?` | 查询 | `1999.0` | ✅ |

### 3.2 测量读数

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:FETC?` | 查询 | `<primary>,<secondary>` 两个定点数，基础 SI 单位 | ✅ |
| `:FETC:INT?` | 查询 | 前面板格式化字符串，**GBK 编码**，4 段（见 §6） | ✅ |

`:FETC?` 只是"最近一次完成的测量"的原始数值，不会触发新测量。改完频率/功能/量程后要等至少一个测量周期再读。

### 3.3 测量速度（积分时间）

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:APER?` | 查询 | `FAST` / `MEDium` / `SLOW` | ✅ |
| `:APER FAST` | 设置 | `exec success` | ✅ |
| `:APER MED` | 设置 | `exec success` | ✅ |
| `:APER SLOW` | 设置 | `exec success` | ✅ |

- 查询返回 `MEDium`（不是 `MED`），解析要容忍大小写与长拼写。
- 三种速度对应约 **40 ms / 110 ms / 280 ms** 一个测量周期（数值为实测近似值）。

### 3.4 激励条件

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:FREQ:CW?` | 查询 | 频率（Hz，数值） | ✅ |
| `:FREQ:CW <hz>` | 设置 | 10 … 100000（ET4510 支持任意整数 Hz） | ✅ |
| `:VOLT:LEV?` | 查询 | 交流电平（mV，数值） | ✅ |
| `:VOLT:LEV <mv>` | 设置 | 10 … 2000（mV） | ✅ |
| `:BIAS:VOLT:LEV?` | 查询 | 直流偏置（mV，数值） | ✅ |
| `:BIAS:VOLT:LEV <mv>` | 设置 | 0 … 1500（mV） | ✅ |

### 3.5 测量功能与等效模型

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:FUNC:IMP:A?` | 查询 | `AUTO` / `R` / `C` / `L` / `Z` / `DCR` / `ECAP` | ✅ |
| `:FUNC:IMP:A <参数>` | 设置 | 同上；`AUTO` 为自动选择主参数 | ✅ |
| `:FUNC:IMP:B?` | 查询 | `X` / `D` / `Q` / `THR` / `ESR` | ✅ |
| `:FUNC:IMP:B <参数>` | 设置 | 同上；`THR` = 相位角 | ✅ |
| `:FUNC:IMP:EQU?` | 查询 | `SERial` / `PALlel`（固件拼写，非 parallel） | ✅ |
| `:FUNC:IMP:EQU <参数>` | 设置 | 发 `SER` 或 `PAL`；发 `PAR` 会被拒绝 | ✅ |
| `:FUNC:IMP:RANG:AUTO?` | 查询 | 自动量程状态（`ON`/`OFF` 或 `1`/`0`，两种都兼容） | ✅ |
| `:FUNC:IMP:RANG:AUTO ON` | 设置 | 打开自动量程 | ✅ |
| `:FUNC:IMP:RANG:AUTO OFF` | 设置 | **锁定当前量程**（固件没有"指定量程档"的命令） | ✅ |
| `:FUNC:DEV:MODE?` | 查询 | `ON` / `OFF`（Δ/相对测量模式） | ✅ |
| `:FUNC:DEV:MODE ON\|OFF` | 设置 | 打开/关闭 Δ 模式（开启时以当前主参数为参考值） | ✅ |
| `:FUNC:COM?` | 查询 | `MAX` / `MIN` / `AVG` / `OFF` | ✅ |
| `:FUNC:COM <参数>` | 设置 | 开启 MAX/MIN/AVG 统计保持 | ✅ |
| `:FUNC:COMV?` | 查询 | 当前统计值；未开启时返回 `OFF`；过载可能返回 `--OL--` | ✅ |

### 3.6 显示页

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:DISP:PAGE?` | 查询 | `MEASurement` / `COMPset` / `STSTem`（**系统页是固件 typo**） | ✅ |
| `:DISP:PAGE MEAS` | 设置 | 测量页 | ✅ |
| `:DISP:PAGE COMPset` | 设置 | 比较器设置页 | ✅ |
| `:DISP:PAGE SYST` | 设置 | 系统页 | ✅ |

### 3.7 系统与蜂鸣器

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:SYST:BEEP` | 设置 | 立即蜂鸣（`exec success`） | ✅ |
| `:SYST:BEEP:STAT?` | 查询 | `ON` / `OFF` | ✅ |
| `:SYST:BEEP:STAT ON\|OFF` | 设置 | 按键提示音开关 | ✅ |
| `:SYST:BEEP:PASS?` | 查询 | `LON` / `SHO` / `OFF` | ✅ |
| `:SYST:BEEP:PASS <参数>` | 设置 | 合格提示音 | ✅ |
| `:SYST:BEEP:FAIL?` | 查询 | `LON` / `SHO` / `OFF` | ✅ |
| `:SYST:BEEP:FAIL <参数>` | 设置 | 不合格提示音 | ✅ |
| `:SYST:STAR?` | 查询 | `Default` / `LAST` | ✅ |
| `:SYST:STAR <参数>` | 设置 | 开机恢复：`DEFAULT` 出厂设置 / `LAST` 上次设置 | ✅ |
| `:SYST:SOUR?` | 查询 | `INT` / `MAN` / `EXT` | ✅ |
| `:SYST:SOUR <参数>` | 设置 | 触发源：内部 / 手动 / 外部 Handler | ✅ |
| `:SYST:REM` | 设置 | 进入远程模式（锁前面板） | ✅ |
| `:SYST:LOC` | 设置 | 返回本地模式 | ✅ |

### 3.8 比较器（分选）

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:COMP:STAT?` | 查询 | `ON` / `OFF`（或 `1`/`0`） | ✅ |
| `:COMP:STAT ON\|OFF` | 设置 | 打开/关闭比较器 | ✅ |
| `:COMP:TOLERANCE:NOM?` | 查询 | 标称值（数值） | ✅ |
| `:COMP:TOLERANCE:NOM <值>` | 设置 | 标称值，**必须非零**（`0` 被拒绝） | ✅ |
| `:COMP:TOLERANCE:RANG:<通道>?` | 查询 | 该通道容差百分比；未设置返回 `------` | ✅ |
| `:COMP:TOLERANCE:RANG:<通道> <百分比>` | 设置 | -99.99 … +99.99（%）；`--` 清空该通道 | ✅ |
| `:COMP:TOLERANCE:BIN?` | 查询 | 最近一次分选结果（`1`/`2`/`3`/`AUX`/`OUT`）；**仅比较器开启时可用**，否则 `exec err` | ✅ |

通道（必须用**全拼**命令名，缩写 `:COMP:TOL:` 不识别）：

`1L`、`1H`、`2L`、`2H`、`3L`、`3H`、`2NDL`、`2NDH`

### 3.9 列表扫描（7 点）

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:LIST:STAT?` | 查询 | 列表扫描开关状态 | ✅ |
| `:LIST:STAT ON\|OFF` | 设置 | 开/关列表扫描引擎 | ✅ |
| `:LIST:MODE?` | 查询 | `STEP` / `SEQUENCE` | ✅ |
| `:LIST:MODE STEP\|SEQUENCE` | 设置 | 步进 / 顺序扫描 | ✅ |
| `:LIST:PARA <n>,<freq>,<low>,<high>` | 设置 | `n` = 0…6；频率 Hz；`low`/`high` 限值，`--` 表示无限制 | ✅ |
| `:LIST:PARA <n>?` | 查询 | `n,freq,low,high,test,compare`；**只有 `LIST:STAT ON` 时才返回**，否则 `exec err` | ✅ |

- 查询返回 6 个字段，其中 `test`/`compare` 是本次扫描的比较结果（`compare`：`0`=HIGH，`1`=LOW，`2`=IN）。本项目的驱动只消费前 4 个字段。
- 本项目读取/写入列表前会自动临时开启 `LIST:STAT`，完成后再恢复原状态。

### 3.10 校正

| 命令 | 类型 | 返回/参数 | 状态 |
|---|---|---|---|
| `:CORR:EXEC` | 设置 | 对全频点执行开路/短路校正；成功时回复 `exec success`（执行时长未实测，官方只有校正中面板倒数的描述） | ⚠️ 未在真机执行（会覆盖校正数据） |

固件自动判断夹具是开路还是短路（面板显示 `CAL: OPEN n` 或 `CAL: SHORT n` 倒数）。开路和短路各执行一次才算完整校正。

### 3.11 明确不可用 / 未验证的命令

| 命令 | 结果 | 说明 |
|---|---|---|
| `:OUTP:RES?` / `:OUTPUT:RESISTANCE?` | `cmd err` | 手册/SCPI PDF 写了，本固件**不存在**；输出阻抗只能在面板改 |
| `:OUTP:RES 0\|1` | `cmd err` | 同上 |
| `:FUNC:IMP:RANG:VAL?`、`:FUNC:IMP:RANG:MAX?` 等 | `cmd err` | 没有手动量程档位命令 |
| `:CORR?` / `:CORR:EXEC?` | `exec err` | 只有设置形式，没有查询形式 |
| `:CURR:LEV` | 不支持 | 手册注明会报 -230（设备不支持电流源模式） |
| `*RST` | 未验证 | 仅模拟器实现；真机未确认，勿依赖 |
| `*ESR?` / `*CLS` / `*OPC?` / `*SRE?` / `*TST?` | 未发现 | 本固件没有标准错误队列命令 |

---

## 4. 数值格式

- 命令/回复均为 ASCII 文本；数值为 `NR1`/`NR2`/`NR3`（整数/定点/科学计数）。
- `:FETC?` 是两个逗号分隔的定点数（例如解析后 `-133976,21.326`），**不带单位**。
- 设置命令接受十进制数值：`:FREQ:CW 1000`、`:VOLT:LEV 1500`、`:BIAS:VOLT:LEV 0`。
- 本项目的发送端会去掉整数的 `.0`（发 `1000` 而不是 `1000.0`），小数最多保留 6 位。

### 4.1 单位

| 量 | 单位 | 说明 |
|---|---|---|
| 主参数 L/C/R/Z | H / F / Ω | `:FETC?` 返回基础 SI 单位（如 `-133976` → -133.976 kH） |
| 次参数 Q / D | 无量纲 | `D` 是耗散因数、`Q` 是品质因数 |
| 次参数 X / ESR | Ω | |
| 次参数 THR（相位） | 见下方注意 | |

> **实测结论（真机 V6.00.2522.079）**：设 `:FUNC:IMP:B THR` 后，`:FETC?` 返回 `301225,87.7187`，`:FETC:INT?` 返回 `Ls,301.22kH,θ,87.72deg` —— 两个数值一致，说明 **`:FETC?` 的 THR 次参数单位是度（deg）**，不是弧度。本库据此把 THR 的单位标注为 `°`；若用 `THETA` 作参数名会被固件拒绝（只认 `THR`）。
>
> 若只用 `:FETC:INT?`（推荐）：显示串里的单位/角度是仪器的最终显示值，无需自行换算。

### 4.2 过载/空值

面板字符串里可能出现的占位符：

- `--OL--`：过载（overload）
- `------` 或 `--`：未设置/无效（如未设置的比较器容差、空的列表点）
- `-`：该位置无次参数（如 DCR 模式的副参数）

解析时这些一律视为"无值"，不要当 0。

---

## 5. 枚举与固件拼写（坑）

固件返回的枚举不完全符合 SCPI 手册，解析必须宽松：

| 查询 | 固件实际返回 | 设置时发送 |
|---|---|---|
| `:APER?` | `FAST` / `MEDium` / `SLOW` | `FAST` / `MED` / `SLOW` |
| `:FUNC:IMP:EQU?` | `SERial` / `PALlel`（注意拼写） | `SER` / `PAL`（发 `PAR` 会被拒） |
| `:DISP:PAGE?` | `MEASurement` / `COMPset` / **`STSTem`**（系统页 typo） | `MEAS` / `COMPset` / `SYST` |
| `:SYST:STAR?` | `Default` / `LAST`（大小写混合） | `DEFAULT` / `LAST` |
| `:LIST:MODE?` | `STEP` / `SEQUENCE` | `STEP` / `SEQUENCE` |
| `:FUNC:IMP:B?` | `X` / `D` / `Q` / `THR` / `ESR` | 同上；相位是 `THR`（不是 `THETA`） |
| 布尔查询 | `ON` / `OFF` 或 `1` / `0` | `ON` / `OFF` |
| 分选 BIN | `1` / `2` / `3` / `AUX` / `OUT`（也可能是单字符 `O`/`A`） | — |

本项目在 `protocol.rs` 里对上述拼写都做了别名解析。

---

## 6. `:FETC:INT?` 面板格式化串（GBK）

`:FETC:INT?` 是**未在官方手册中记录**但固件支持的查询，返回前面板实际显示的内容，**GBK 编码**（`Ω`、`°`、`±`、`µ` 都是双字节）。这是获取"带单位读数"的最可靠方式。

### 6.1 正常模式

`<主参数标签>,<主参数文本>,<次参数标签>,<次参数文本>`

示例（GBK 解码后，均为真机输出）：

```text
Ls,-174.95kH,Q,3.2194
Ls,-133.98kH,Q,21.326
```

### 6.2 Δ（相对/偏差）模式

`<符号>,<偏差文本>,<主参数标签>,<当前值文本>`

```text
±,-132.42kH,Ls,-54.29kH
```

### 6.3 DCR 模式

主参数是 `DCR`，次参数位置用 `-` 占位：

```text
DCR,632.7MΩ,-,------
```

### 6.4 解析要点

- 按逗号切成 4 段（第 2 段本身不含逗号）。
- 若第 1 段不是合法 ASCII 标签（如 `±`），按 Δ 模式处理。
- SI 前缀集合：`T G M k （无） m u n p f`；单位包含 `Ω`（GBK 双字节）和角度。
- 若客户端只按 UTF-8 解码，`Ω`/`°` 会变成乱码；本库统一用 GBK 解码所有回复。

---

## 7. 比较器工作流

```text
1. :COMP:TOLERANCE:NOM 0.001        # 标称 1 mH（必须非零）
2. :COMP:TOLERANCE:RANG:1L -10      # 通道 1L = -10%
3. :COMP:TOLERANCE:RANG:1H 10       # 通道 1H = +10%
4. :COMP:STAT ON                    # 打开比较器
5. :COMP:TOLERANCE:BIN?             # 读分选结果（仅在 4 之后可用）
```

- 容差命令**必须全拼** `TOLERANCE`/`RANG`，缩写会 `cmd err`。
- 清空通道：`:COMP:TOLERANCE:RANG:1L --`，之后查询返回 `------`。
- `:COMP:TOLERANCE:NOM 0` 会被 `exec err` 拒绝；0 表示"未设置"。
- 比较器关闭时 `:COMP:TOLERANCE:BIN?` 返回 `exec err`（本库映射为 `None`）。
- 次参数通道 `2NDL`/`2NDH` 设置的是"当前测量值"的上下限。

---

## 8. 列表扫描工作流

```text
1. :LIST:STAT ON                    # 必须！否则 :LIST:PARA n? 返回 exec err
2. :LIST:MODE SEQUENCE              # 或 STEP
3. :LIST:PARA 0,1000,--,--          # 第 0 点：1 kHz，无上下限
4. :LIST:PARA 1,10000,--,--         # 第 1 点：10 kHz
5. :LIST:PARA 0?                    # 读回：0,1000,--,--,<test>,<compare>
6. :LIST:STAT OFF                   # 用完关掉（可选）
```

- 7 个点：索引 `0..=6`。
- 写入：`:LIST:PARA <n>,<freq>,<low>,<high>`；`--` 表示无限制。
- 查询返回 `n,freq,low,high,test,compare`；本库只消费前 4 个字段。
- 读取列表项前开启、读完恢复原状态的逻辑已封装在库/CLI/MCP 中。

---

## 9. 校正（`:CORR:EXEC`）

- 固件会对**所有频点**执行一次校正并保存；执行时面板显示 `CAL: OPEN n` / `CAL: SHORT n` 倒数。
- 自动判断夹具状态：开路（什么都不接）→ 执行开路校正；短路（夹具短接）→ 执行短路校正。理想情况下两种各跑一次。
- 执行会**覆盖仪器内已有的校正数据**；本仓库代码已接入但**未在真机执行过**。
- 调用方必须先确认夹具状态；MCP/CLI/GUI 都要求显式确认（`confirm: true` / `--yes`）。

---

## 10. 状态字节 `*STB?`

返回一个 ASCII token 而不是数字，例如：

```text
DO_MEASURE
```

固件字符串中还可见 `USER_CORR`、`REMOTE_CORR`、`FRONT_CORR`（校正/测量状态），可作为辅助诊断。该命令不在官方 SCPI PDF 中，属于固件实际支持但未文档化的命令。

---

## 11. 实现建议（客户端作者）

1. **串口独占**：同一时刻只允许一个进程打开 `/dev/ttyACM0`。多进程场景用 `lcr-gui` 的 HTTP 透传。
2. **一问一答**：每条命令后读走一行；不要连续发多条命令（固件可能只处理第一条）。
3. **改条件后等待**：改频率/功能/量程/电平后等待至少一个测量周期（FAST≈40 ms、MED≈110 ms、SLOW≈280 ms）再 `:FETC?`，否则拿到旧值。
4. **读数优先用 `:FETC:INT?`**：它带模式和单位；`:FETC?` 只适合纯数值采集。
5. **解析宽松**：枚举大小写/拼写、布尔 `ON`/`1`、占位符 `--`/`------`/`-`/`--OL--` 都要容错。
6. **GBK**：所有回复按 GBK 解码；只按 ASCII/UTF-8 解析会破坏 `Ω`/`°`/`±`。
7. **超时后 drain**：超时回复可能迟到，发送下一条命令前清空输入缓冲，防止错位。
8. **远程模式**：`:SYST:REM` 锁面板，调试完记得 `:SYST:LOC`。
9. **`--read-only`**：对仪器只读场景（展示/监控）建议启用；本项目的 MCP/GUI/CLI 都支持。

---

## 12. 手册 vs 真机差异

| 手册/SCPI PDF 说法 | 真机（V6.00.2522.079）实际 | 本项目处理 |
|---|---|---|
| 设置命令不需要应答 | **每条命令都回一行**（`exec success` / `cmd err` / `exec err`） | 每条命令都读取应答 |
| 指令帧尾 `0x0A`，回复用回车 | 发送 `\r\n` 最稳，固件也接受裸 `\n`；回复以 `\r\n` 结束 | 发 `\r\n`，按 `\n` 分帧 |
| `:OUTPut:RESistance`（SCPI PDF 有专章） | 本固件不存在，`cmd err` | 不实现；文档说明限制 |
| `:APER?` 返回 `FAST`/`MEDium`/`SLOW`（PDF 一致） | 同上；但设置时发 `MED` | 枚举别名解析 |
| `:DISP:PAGE?` 返回 `MEASurement`/`COMPset`/`SYSTem` | 系统页实际返回 **`STSTem`**（固件 typo） | 别名解析 |
| `:FUNC:IMP:EQU?` 返回 `SERial`/`PALlel` | 一致；设置时只能发 `SER`/`PAL` | 发 `PAL` |
| `:SYST:STAR?` 返回 `DEFAULT`/`LAST` | 实际 `Default` / `LAST`（大小写混合） | 别名解析 |
| `:FETC?` 示例 `1e-3, 0.1025`（NR3） | 真机为定点数值；解析兼容科学计数 | 按 f64 解析 |
| `:LIST:PARA n?` 可直接查询 | 必须 `LIST:STAT ON`，否则 `exec err` | 查询前临时开启再恢复 |
| `:COMP:TOLERANCE:NOM 0` 可设置 | 被拒绝（`exec err`），标称必须非零 | 拒绝 0 |
| `:CORR:EXEC` 存在 | 存在，但会覆盖全频点校正数据；未在真机验证 | 实现 + 强制确认 |
| 手动量程（`RANG:VAL` 等） | 固件没有；只有自动量程开关 | 只提供自动量程 |

---

## 13. 验证矩阵（本项目代码层面）

| 操作 | 驱动方法 | 真机验证 |
|---|---|---|
| 识别/状态 | `info` / `status_token` / `scpi_version` | ✅ |
| 读数 | `fetch_raw` / `fetch_display` / `reading` | ✅ |
| 频率/电平/偏置 | `set_frequency_hz` / `set_level_mv` / `set_bias_mv` | ✅ |
| 功能/等效/自动量程/Δ | `set_main_parameter` / `set_secondary_parameter` / `set_equivalent` / `set_range_auto` / `set_deviation_mode` | ✅ |
| 速度 | `set_aperture` | ✅ |
| 显示页 | `set_display_page` | ✅ |
| 比较器 | `set_comparator_*` / `comparator_*` / `comparator_bin` | ✅ |
| 列表扫描 | `set_list_*` / `list_point` / `list_points` | ✅ |
| 蜂鸣器/触发/开机/触发源 | `beep*` / `trigger` / `set_start_mode` / `set_trigger_source` | ✅ |
| 本地/远程 | `remote` / `local` | ✅ |
| 校正 | `execute_correction` | ⚠️ 未执行 |
| 输出阻抗 | —（固件不支持） | ❌ |

---

## 14. 参考资料

- 官方用户手册（ET45 系列）：<https://www.easttester-cn.com/uploads/ET45-series-LCR-Meter-User-Manual-.pdf>
- 官方用户手册（ET44 系列）：<https://www.easttester-cn.com/uploads/ET44-Series-lcr-meter-user-manual-.pdf>
- 官方 SCPI 协议（11 页，2023 版）：<https://www.easttester-cn.com/uploads/et44et45_scpi-protocol2023.pdf>
- 更完整的 13 页 SCPI 协议（含 `LIST`/`OUTPut` 章节，社区转载）：`https://github.com/philpagel/ET44.py/blob/main/documents/20230306_ET44_ET45_SCPI_.pdf`
- 本仓库调研笔记：[`docs/research/manual-notes.md`](research/manual-notes.md)
  （原始证据如 ET44.py 源码摘录、固件字符串、厂商上位机字符串在本地 `docs/research/evidence/`，因版权/体积不入库）
