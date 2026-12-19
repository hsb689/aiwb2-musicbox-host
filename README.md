# Ai-WB2 MusicBox 控制台

基于 **Rust + Tauri 2** 的 Windows 桌面上位机，对应《Ai-WB2 蓝牙音乐 / 灯光 / 温湿度控制器 —— 上位机开发说明 V1.0》。

下位机通过 Nordic UART 兼容 BLE GATT 明文服务通信；本项目实现连接与自动重连、串行命令 / ACK 流控、对时、10 个歌曲槽、16 个闹钟、FHT30-TR 温湿度、9 种 WS2812 灯效、音乐试听、原始帧日志与完整备份恢复。**v1.1.0 新增：在“歌曲库 → 导入音乐”中直接选择 MIDI / WAV / MP3 / FLAC / OGG / M4A 文件；v1.2.0 新增：灯效模式 7 温度热力条、模式 8 湿度热力条；v1.3.0 改进：MP3/WAV 等音频改为“蜂鸣器长音简化版”（保留整首歌时长、避免 100 ms 碎音）；v1.4.0 适配新版固件：单曲步数上限由 240 提升到 512。完整歌曲仍强烈建议先转 MIDI 再导入。**

![概览页](docs/screenshots/overview.png)

> 截图使用内置的浏览器演示数据生成，用于展示已连接后的界面。真实桌面窗口见 [real-desktop.png](docs/screenshots/real-desktop.png)。

## 功能

### P0 必须项

| 需求 | 实现 |
|---|---|
| BLE 扫描 / 连接 / 断开 / 自动重连 | 扫描 `Ai-WB2-MusicBox`（广播名或服务 UUID），连接后自动发现服务、写特征与 Notify 特征；订阅 Notify（由 `btleplug` 写入 CCC=`0x0001`）；意外断开后按 3 秒间隔自动重连上次设备，可在顶栏关闭 |
| 命令 / 响应队列 | 全部写操作经同一 `tokio::sync::Mutex` 串行化；每条命令等待匹配 opcode 的 ACK 或查询事件，超时 2000 ms，错误 / 超时以 Toast 和日志窗口可见；另有高层事务锁，防止初始化等流程插入 `SONG_BEGIN → SONG_DATA → SONG_COMMIT` |
| 连接初始化 | 每次连接后自动：`SET_TIME` → `GET_TIME(valid=1)` → `GET_LED` → `GET_ENV` → 读取 16 个闹钟 → 读取 10 个槽位信息 → `GET_PLAY_STATUS` → `SET_ENV_INTERVAL`，并在总览中显示进度 / 错误 |
| 对时 | Rust 后端取本机当前**本地**日期时间与星期（0=周日）；提供“重新初始化 / 立即对时”；每 10 分钟静默重发一次以缓解软件时钟漂移 |
| 歌曲管理 | 10 槽列表、名称 / 有效 / 空 / 音符数显示；读取完整音符（每块 4 步）；编辑名称、频率、时长；新增、删除、上移、下移音符；**直接选 MIDI / WAV / MP3 / FLAC / OGG / M4A：MIDI 保留原音符与节奏，音频自动整理为长音简化版（完整歌曲优先用 MIDI）**；本机 Web Audio 试听；设备 `PLAY_SONG` 单次 / 循环试听与停止；上传进度、状态与读回校验；覆盖现有槽；删除槽 0 后提示并自动读回内置 `WeWishXmas` |
| 歌曲备份 | 单曲 JSON（固件字段名 `freq_hz,duration_ms`）与 CSV 导出；导入 JSON / CSV 或 MIDI / 音频文件到草稿；完整工程备份包含所有有效歌曲、16 个闹钟、灯效、温湿度周期与历史 |
| 闹钟管理 | 16 槽列表、快速启用 / 停用、编辑、清空、新建、全部读取；单次 / 每天 / 每周 / 每年；日期 / 闰年规则校验；歌曲选择；写入后 `GET_ALARM` 读回核对；已写入本机备份 |
| 温湿度面板 | 解析 `0xD0` 有符号温度 / 湿度、valid、error 1–4；实时大数字、状态标签、错误说明；`SET_ENV_INTERVAL` 周期设置（0 或 500–86,400,000 ms）；`GET_ENV` 立即读取；SVG 双轴曲线、悬浮数值、统计、最近记录表、CSV 导出、本机历史 |
| 灯效控制 | 9 种模式卡片（含温度 / 湿度热力条）、速度 1–255、亮度 0–100、RGB 颜色选择；本机灯环按 **40 颗**逐点模拟两路同步画面；`SET_LED` / `GET_LED`；点击模式、滑条 / 颜色 `change` 后自动下发；限频 ≥1 秒，写入期间合并后续修改，失败不自动死循环重试 |

### P1 建议项

- JSON / CSV 歌曲导入导出（CSV 支持 BOM、`#` 注释、空行、可选表头）；MIDI 与常见音频格式自动转录（音频为长音简化版，完整歌曲优先用 MIDI，见“导入已有音乐”）。
- 完整备份导出、从 JSON 文件校验载入、一键恢复到设备（逐首上传并核对、写 16 个闹钟并读回、写灯效和温湿度周期、刷新 10 个槽位信息）。
- 应用重启后保留上次自动备份；曲库 / 闹钟 / 灯效 / 温湿度周期 / 历史可恢复。
- 10 分钟静默重对时；播放期间轮询 `GET_PLAY_STATUS` 显示音符进度，停止后停止轮询，避免无意义日志。
- TX / RX / INFO / WARN / ERROR 日志窗口：原始十六进制、搜索、类型过滤、自动滚动、最多 1200 条。
- 全中文桌面界面，六页工作台，1120×720 以上窗口自适应。

### 明确不在范围内

- 不做 OTA、BLE 配对 / 绑定 / 加密。
- 不做下位机侧的温湿度报警阈值、周计划组合、多首连播队列。
- 不实现原音频播放、伴奏分离、多声部和弦还原或歌声克隆；蜂鸣器只播放单音旋律。MIDI 会取最高声部，MP3 等音频只提取近似主旋律并简化为长音版，自动结果需在编辑器中试听后删改；完整歌曲优先用 MIDI。

## 快速开始

### 环境

- Windows 10 / 11，已安装 **WebView2 Runtime**（Win11 通常自带；Win10 可从 Microsoft 官网安装 Evergreen Runtime）。
- Rust 工具链：本工作区已有 `tools\cargo` 与 `tools\rustup`（`stable-x86_64-pc-windows-gnu`，rustc 1.98.0），`build.ps1` 会自动识别；其他机器也可把 `cargo` 放入 PATH。
- GNU 工具链需要 MinGW-w64 的 `x86_64-w64-mingw32-gcc` / `windres` 在 PATH 中；当前工作区使用已配置的 `sgl-vscode-v1.0\mingw64`。
- 前端为打包进二进制的静态 HTML / CSS / JS，**不需要 Node.js、npm 或额外安装包**。依赖已缓存在 `tools\cargo\registry`，可离线构建。

### 构建与运行

在项目目录执行：

```powershell
# 运行 37 项纯 Rust 单元测试，并生成 debug 可执行文件
.\build.ps1 -Test -Offline

# 生成优化后的 release 可执行文件（使用工作区已缓存依赖）
.\build.ps1 -Release -Offline -Test

# 启动（默认优先 release，再退回 debug）
.\run.ps1

# 只运行已有 debug 构建
.\run.ps1 -DebugBuild -NoBuild
```

其他机器无离线缓存时，去掉 `-Offline` 即可让 Cargo 联网下载依赖。构建产物：

```text
target\release\aiwb2-musicbox-host.exe
```

已构建好的便携发行目录在 [`dist\AiWB2-MusicBox`](dist/AiWB2-MusicBox)：双击其中的 `Launch.bat`（或直接运行 exe）即可，无需安装 Rust 或 Node.js；请保留同目录的 `WebView2Loader.dll`。根目录的 `build.ps1` 可重新生成该目录所需的两个二进制文件，或直接使用 `target\release` 下的文件。

如果本机 `tools\cargo` 不存在，脚本会使用 PATH 中的 Cargo；请按 Rust 官方文档准备 MSVC 或 GNU 目标对应的链接环境。

> GNU 链接器在本机可能打印一条 `linker stderr: corrupt .drectve at end of def file` 警告，这是该 MinGW / Rust GNU 组合的已知非致命提示，不影响生成的程序。

### 连接真实设备

1. 给 Ai-WB2-12F 与灯带正确供电（灯带独立 5V、与模组共地；WS2812 首次调试亮度建议 ≤30%）。
2. 启动程序，确认操作系统蓝牙已打开；点击右上角“连接设备”。
3. 在弹出的扫描结果中点击 `Ai-WB2-MusicBox` 的“连接”。扫描约 4 秒；若设备已被手机或其他电脑占用，先断开原连接。
4. 连接后程序会自动订阅 Notify 并完成对时、配置读取与周期下发。首次初始化失败时，顶部会出现带具体错误的横幅与“重新读取”按钮。
5. 断开或关闭程序不会清除设备上的闹钟、灯效与歌曲；重新上电后设备无有效时间，下次连接会再次自动对时。

**未连接设备的演示**：直接用 Chrome / Edge 打开 `ui\index.html`。此时 `ui\mock-bridge.js` 会在检测不到 Tauri 运行时的情况下提供模拟蓝牙外设、协议帧与流程，便于预览界面或演示；真实 Tauri 应用中 `window.__TAURI__` 已存在，模拟桥完全跳过，不会伪造设备数据。演示数据保存在浏览器 `localStorage`，重新加载会重置模拟设备。

## 界面

| 概览 | 歌曲库 |
|---|---|
| ![概览](docs/screenshots/overview.png) | ![歌曲库](docs/screenshots/songs.png) |
| **温湿度** | **灯效** |
| ![温湿度](docs/screenshots/env.png) | ![灯效](docs/screenshots/led.png) |

另有闹钟页、通信日志页、扫描连接弹窗、“备份与恢复”弹窗与流程进度遮罩。

## 典型流程与协议实现

### 传输与流控

- 所有多字节整数由 Rust 侧以小端编码 / 解码；发送帧长度 ≤20 字节。写特征统一使用 `Write Without Response`，业务结果一律等待 Notify 的 ACK 或事件。
- Notify 由独立异步任务持续读取。`0xD0` 温湿度通知在任何时刻都会立即解析并发出 `ble://env` 给前端；同时以非阻塞方式投递给等待中的 `GET_ENV` 查询，不会因周期上报堆积阻塞通知任务。
- 写命令前清空遗留通知队列；等待期间忽略 opcode 不匹配的 ACK、非预期通知并记入日志；同 opcode 的迟到 ACK 仍可能被当作当前重复命令响应，这是协议没有事务 ID 的固有限制。
- 非零状态 ACK 映射为中文错误 `设备返回错误 <NAME> (0xNN)：<说明>`，覆盖 `BAD_LENGTH / BAD_PARAM / TIME_NOT_SET / SLOT_EMPTY / FLASH_ERROR / BUSY / SEQUENCE_ERROR / UNSUPPORTED`。
- 单条超时严格为 2000 ms；错误不自动盲目重试普通写命令（避免 Flash 写入等非幂等操作重复）。只有整首歌曲上传按协议建议，在超时 / 序列异常时**从 `SONG_BEGIN` 整首重试一次**，绝不单独重发 `SONG_DATA`。

### 导入已有音乐（完整歌曲优先用 MIDI）

入口：**歌曲库 → 导入音乐**（也可在空槽位页面点击导入）。导入的文件只会替换“当前选中槽位”的上位机草稿，**不会直接写设备**；先点“本机试听”检查，删改不理想的音符后再“上传到设备”。

**先选对文件类型：**

- **完整歌曲强烈建议先转成 MIDI 再导入。** MIDI 明确记录每个音符的音高、起止时间和速度变化，不会从混音里“猜音高”，因此旋律与节奏最准确。可用常见转 MIDI 工具 / 扒谱工具先把 MP3 转成 `.mid`。
- MP3 / WAV / FLAC / OGG / M4A 只有混合后的波形。本程序会提取近似主旋律并整理成**蜂鸣器长音简化版**，适合单音乐器、口哨、清晰哼唱；对和弦密集、鼓点重的完整歌曲会丢失细节，效果明显不如 MIDI。v1.2.0 及以前版本从混音里频繁跟踪到伴奏 / 琶音，240 步只覆盖约 40 秒、音符中位仅约 100 ms，听起来就是“滴滴滴”；v1.3.0 已改为覆盖整首歌的长音简化版，v1.4.0 进一步把步数上限提升到 512。

| 输入 | 处理方式 |
|---|---|
| `.mid` / `.midi` | `midly` 解析标准 MIDI 文件（Format 0/1/2、变速度、运行状态、SMPTE 时间码）。忽略第 10 通道打击乐，在任意时刻取正在发声的最高音作为主旋律；同一音高在边界重新起音时会自动插入 30 ms 间隔，避免重复音被合并成长音 |
| `.wav` / `.mp3` / `.flac` / `.ogg` / `.m4a` / `.aac` | `symphonia` 解码为 PCM，混为单声道并降采样到约 8 kHz；每 25 ms 用 1024 点 Hann 窗 FFT 计算 E4–F6 的谐波显著度，再用 Viterbi 平滑出较高、持续的主旋律轨迹；超过 12 秒的音频以 250 ms 为基础步长取多数音高、合并连续同音，超过 512 步时从最短段开始并入相邻段 |
| `.json` / `.csv` | 沿用原有歌曲 JSON / CSV 解析（支持 `freq_hz,duration_ms`、`freqHz,durationMs` 等别名） |

共同的整理规则：

- 文件最大 **32 MB**；音频最多分析前 **240 秒**（内存与耗时上限），超过部分不会导入。
- 整体按八度移调到以 C5 附近为中心的听感区间，再把超出 G3–G6（约 196–1568 Hz）的单音折叠回该范围；提示中会显示移调了多少半音。
- 整理为最多 **512 步**（需搭配已升级到 512 步上限的固件），时长四舍五入到 10 ms，协议允许单步最长 **30 秒**。MIDI 超过 512 步时先删掉不承担“同音重复间隔”的最短休止，仍超限则保留前 512 步并标记截断。
- **音频长音简化版**：超过 12 秒的音频使用 250 ms 基础步长（12 秒以内用约 100 ms）；若仍超过 512 步，优先合并最短的发声段到同音或更长的相邻段，以保留整首歌的时长。单步时长通常为 250 ms 的倍数，不再被截成约 40 秒。
- 歌名取 MIDI 的 `TrackName` 或音频文件名（去扩展名），按协议自动裁到 12 字节以内；可在编辑区改名。
- 导入结果只是**草稿**：不会自动上传，也不会自动覆盖设备上的同名槽。

**关于音质的实话**：无源蜂鸣器只有一个声部，原曲的伴奏、和弦、鼓点、混响与歌声无法原样还原。MIDI 文件通常能得到较准确的主旋律与节奏；对完整 MP3 歌曲，本程序只能给出长音简化版，复杂编曲可能不准、需要手工删改。想要较好效果，优先用 MIDI，或使用单音乐器 / 口哨 / 清晰哼唱的录音。

开发者可用同一套 Rust 管线做离线探测：

```powershell
$env:TMP = "$PWD\.tmp"; $env:TEMP = $env:TMP
cargo run --offline --manifest-path core-tests\Cargo.toml --example import_probe -- "D:\Music\song.mp3"
```

### 歌曲上传

1. 前端预校验名称 ≤12 字节、步数 1–512、频率 0–20000、时长 1–30000。
2. Rust 先 `GET_PLAY_STATUS`；若目标槽正在播放则 `STOP_MUSIC`。
3. `SONG_BEGIN` 等 ACK；按每块 ≤4 步发送 `SONG_DATA`，校验 ACK `aux == start + n`。
4. `SONG_COMMIT` 等 ACK 且 `aux == note_count`；`GET_SONG_INFO` 读回 `valid=1`、名称、步数一致。
5. 任一步失败：第一次失败从 `SONG_BEGIN` 整首重试一次，再失败则中止并展示错误；每个阶段通过 `song://progress` 事件推进界面进度条。

### 歌曲读取 / 删除

- 先 `GET_SONG_INFO`；空槽（非 0 槽）直接提示；从 `start=0` 循环 `SONG_READ`，直到收齐 `note_count`，每块核对 slot 与 start，避免死循环与错位。
- 删除当前正在播放的槽前自动 `STOP_MUSIC`；`SONG_DELETE 0` 后读回 `GET_SONG_INFO` + `SONG_READ`，界面提示恢复内置 31 步 `WeWishXmas`。

### 闹钟

- 编辑与读回使用 `0x10 / 0x11 / 0x90`；保存后立刻 `GET_ALARM` 核对，列表快速开关同样先 `SET_ALARM` 再读回。
- 单次按指定年份校验 2 月天数；每年允许 2 月 29 日；每周 0=周日；禁用槽允许宽松零值，清空写入全 0。
- 保存参数前按重复类型归一化无关字段（例如每天闹钟年月日与星期清零），符合固件语义并减小歧义。

### 温湿度

- `0xD0` `int16` 温度 / `uint16` 湿度按 0.01 定点除以 100 显示；`valid=0` 或 `error != 0` 时不显示伪造数值，并显示错误阶段（参数/驱动、I²C 写、I²C 读、CRC）。
- 前端只把有效（`valid=1 && error=0`）读数追加进历史；同一读数在 650 ms 内只记一次，避免 `GET_ENV` 响应与对应通知重复入库。
- 历史最多 1800 条，保存在 WebView `localStorage` 并随完整备份导出。
- **协议没有 GET_ENV_INTERVAL**：程序在首次连接时按本地保存的周期（默认 2000 ms）自动 `SET_ENV_INTERVAL`，之后每次初始化也按当前设定下发；界面已明确说明。

### 灯效

- 模式 0–8、速度 1–255、亮度 0–100、RGB 0–255；Rust 与 JS 双重校验。`SET_LED` / `GET_LED` 仍为 7 字节配置帧，模式字段扩展为 7 / 8，无需改变帧格式。
- **模式 7 `TEMP_HEATMAP` 温度热力条**：固定量程 0–40℃；第 `i` 颗（`i=0..39`）代表 `i/39×40℃`。亮灯颗数 `clamp(ceil(当前温度℃), 1, 40)`：0℃ 及以下按最冷端亮 1 颗，超过 40℃ 按最热端亮 40 颗；26.5℃ → 前 27 颗亮、后 13 颗灭。每颗亮灯按灯位对应温度取热力图颜色：**深蓝 → 青 → 绿 → 黄 → 橙 → 红**。
- **模式 8 `HUMIDITY_HEATMAP` 湿度热力条**：固定量程 0–100%RH，每颗约 2.5%RH；亮灯颗数 `clamp(ceil(当前湿度 / 2.5), 1, 40)`，例如 56.78%RH → 前 23 颗亮。颜色按灯位比例做同一 0→1 热力图渐变（干 → 湿：深蓝 → 青 → 绿 → 黄 → 橙 → 红）。**说明：** 协议原文只写“由干到湿做热力图渐变”，未像温度那样列出湿度色标；本项目按同一热力渐变实现预览，若固件采用反向（干红湿蓝）或独立湿度色标，请以固件为准，调整 `ui/app.js` 中 `HEAT_STOPS` / 湿度映射即可。
- 热力条模式由温度 / 湿度读数与灯位自动决定颜色和亮灯长度，**速度与 RGB 不生效**，界面会禁用这两项；亮度仍保留为全局缩放系数（若固件忽略亮度，以设备实际表现为准）。当处于热力条模式且没有有效温湿度读数时，预览不亮并在中心显示“等待有效温度 / 湿度读数”；连接状态下切换热力条模式会自动 `GET_ENV` 取一次读数。
- 温度 / 湿度读数无效（`valid=0` 或 `error≠0`）时热力条不显示伪造长度；周期通知或 `GET_ENV` 到达后，预览长度、颗数和仪表盘摘要会立即更新。
- 前端对滑条 / 颜色仅在 `change`（松手）或点击模式后触发；下发队列强制间隔 ≥1080 ms；写入期间有新改动则合并为一次待发送，写完后按剩余冷却时间再发；失败时保留草稿与“有未下发修改”，不自动无限重试。
- 彩虹类模式颜色字段无效果，但始终保留合法 RGB；`CHASE` 的 RGB 为全黑时按固件语义为彩虹。
- 恢复出厂默认的预览值为彩虹流动 / 速度 128 / 亮度 30%；实际值以每次连接后的 `GET_LED` 为准。

### 连接 / 重连

- 后台连接任务用 `tokio::select!` 同时等待 Notify 与每 800 ms 一次的 `is_connected` 检查（btleplug 在 Windows 上的通知流不会因物理断开而结束）；发现掉线后发 `ble://disconnected`。递增 generation 区分主动断开与旧任务退出，避免重连后旧通知任务误清状态。
- 前端收到非主动断开后设置 3 秒重连定时器；连上后重新执行完整初始化。自动重连可随时取消；取消只阻止后续尝试，不打断已在进行的连接。
- 超过 10 分钟未对时且已初始化、在线时，静默 `SET_TIME + GET_TIME` 并刷新显示；投影时钟按本机经过秒数线性显示设备时间。

## 数据与文件

### 目录选择

- 应用数据首选 `%APPDATA%\com.aiwb2.musicbox`；导出首选 `文档\AiWB2-MusicBox`。
- 如果当前进程对 AppData / 文档目录没有写权限，启动时会自动改用可写目录（依次尝试程序旁的 `aiwb2-data\data` / `aiwb2-data\exports`、临时目录）。界面“备份与恢复”弹窗会显示实际生效的路径。
- WebView2 数据目录同样先探测可写性：`%LOCALAPPDATA%\aiwb2-musicbox\webview` → `%APPDATA%\aiwb2-musicbox\webview` → 程序旁 `aiwb2-data\webview` → 临时目录。这样既避免只读安装目录问题，也避免 WebView2 首次创建环境时卡住。

### 文件

| 文件 | 位置 / 说明 |
|---|---|
| 自动备份 `backup.json` | 应用数据目录；每次初始化、上传、保存闹钟、灯效写入、周期设置、备份恢复后写入；温湿度历史变化时节流写入 |
| 完整备份 `aiwb2-backup-YYYYMMDD-HHMMSS.json` | 导出目录；含 `formatVersion:1`、`exportedAt`、已下载的全部有效 `songs`、16 个 `alarms`、`led`、`envIntervalMs`、`envHistory` |
| 单曲 `song-NN-name.json` | `name` + `notes:[{freq_hz,duration_ms}]`，也带 `format:"aiwb2-song-v1"` |
| 单曲 `song-NN-name.csv` | 表头 `freq_hz,duration_ms`，每行一步 |
| 环境历史 `env-history-时间戳.csv` | `time,epoch_ms,temperature_c,humidity_rh,temp_raw,humidity_raw,valid,error` |

备份 JSON 中的歌曲字段与前端 IPC 均使用 camelCase（`freqHz` / `durationMs` / `songId` / `envIntervalMs`）；单曲导入同时接受 `freq_hz/duration_ms`、`freqHz/durationMs`、`freq/duration` 等别名，JSON 顶层可为对象或裸音符数组。

恢复完整备份时：

- 导入的文件先在 Rust 中校验版本、槽位不重复、每首 1–512 步与参数范围、闹钟恰好 16 个且字段合法、灯效 / 周期合法；校验失败不会修改设备。
- 写入顺序：逐首 `upload_song` → 16 个 `SET_ALARM + GET_ALARM` → `SET_LED` → `SET_ENV_INTERVAL` → 重新 `GET_SONG_INFO` 10 个槽位核对缓存。
- 仅覆盖备份中出现的歌曲槽，不删除未出现在备份里的设备歌曲；温湿度历史采用备份中的历史（只保存在上位机）。
- 中途失败会弹出明确错误并尝试重读设备状态。

## 代码结构

```text
aiwb2-musicbox-host/
├─ src/
│  ├─ protocol.rs    协议常量、编解码、参数校验与 15 项单元测试
│  ├─ ble.rs         btleplug 扫描 / GATT / Notify、串行 transact、高层业务、进度事件
│  ├─ imports.rs     歌曲 JSON / CSV 解析与规范化导出（6 项单元测试）
│  ├─ melody.rs      原始音符段整理、八度移调、512 步限制（5 项单元测试）
│  ├─ midi_import.rs MIDI 解析、最高声部提取、重复音间隔（5 项单元测试）
│  ├─ audio_import.rs Symphonia 解码 + YIN 音高检测 + 音频转录（3 项单元测试）
│  ├─ music_import.rs 按扩展名分发、base64 入口、导入报告（3 项单元测试）
│  ├─ files.rs       备份数据模型 / 校验、可写目录探测、文件导出与自动备份
│  ├─ logging.rs     内存日志环（1200 条）与 ble://log 事件、十六进制格式
│  ├─ error.rs       统一错误类型
│  └─ lib.rs         Tauri 命令、流程锁包装、应用初始化、WebView 目录兜底
├─ ui/
│  ├─ index.html     六页中文工作台 + 弹窗 / 遮罩 / SVG 图标
│  ├─ styles.css     设计系统、布局、动画、1120px 以上适配
│  ├─ app.js         状态管理、事件、歌曲 / 闹钟 / 温湿度 / 灯效 / 备份逻辑、SVG 图表
│  └─ mock-bridge.js 仅浏览器直接打开时的演示桥（Tauri 内完全不启用）
├─ core-tests/       不依赖 Tauri 的纯 Rust 测试宿主（直接 #[path] 引用生产源码，单一来源）；examples/import_probe.rs 可离线解析音乐文件
├─ capabilities/     Tauri 2 权限（窗口 label：aiwb2-musicbox）
├─ icons/            由 scripts/make_icon.py 生成的图标
├─ docs/screenshots/ README 截图
├─ build.ps1         识别工作区 / PATH 工具链、构建、运行单元测试
└─ run.ps1           启动已构建程序
```

### Rust 命令清单

`scan_devices`、`connect_device`、`disconnect_device`、`connection_status`、`sync_time`、`get_time`、`get_alarm`、`set_alarm`、`get_song_info`、`read_song`、`upload_song`、`delete_song`、`get_env`、`set_env_interval`、`get_led`、`set_led`、`play_song`、`stop_music`、`get_play_status`、`get_logs`、`clear_logs`、`get_app_info`、`export_backup_json`、`save_autosave_json`、`load_autosave_json`、`parse_backup_file`、`import_song_file`、`import_music_file`、`export_song`、`export_env_history_csv`。

前端事件：`ble://log`、`ble://env`、`ble://disconnected`、`song://progress`。

## 验证

已执行的验证（2026-12-19）：

- **纯 Rust 单元测试**：`core-tests` 中 40 项全部通过，覆盖时间、闰年、ACK 状态、闹钟各重复类型、歌曲 12 字节名称 / 分块 / 读事件 / 512 步边界编码、温湿度定点数 / 负数 / 故障、周期边界、LED、播放状态、JSON / CSV 导入导出、文件名清洗，以及 MIDI 多轨 / 变速度 / 和弦取最高声部 / 重复音间隔、FFT 音高识别、WAV 正弦旋律转录、长音简化与 512 步合并、静音拒绝、512 步截断、移调、base64 导入入口等。
- **前端语法**：`node --check ui/app.js`、`node --check ui/mock-bridge.js` 通过。
- **浏览器演示桥端到端**：扫描 → 连接 → 自动初始化 → 自动读取槽 0；新增 / 修改音符并上传（32 步）；设备播放 / 停止；切换槽位与放弃修改确认；JSON / CSV 导入；**模拟 `.mp3` 文件导入，解析遮罩、16 步草稿、未上传标记、Toast 与槽位状态正常**；删除槽位与新建草稿；闹钟保存、快速停用、单次编辑、清空；`GET_ENV` 与周期 500/1000 ms 下发、非法周期 300 ms 被拒绝；LED 模式 / 亮度写入、限频、读回；**灯效 7 / 8 热力条：9 张模式卡片、40 点预览、26.5℃→27 颗、5℃→5 颗、38℃→38 颗、56.78%RH→23 颗、温度 / 湿度无效时熄灭、速度与 RGB 禁用、读数更新后摘要同步**；完整备份导出 → 一键恢复到设备；曲线悬浮提示与范围切换。全过程浏览器控制台 0 error / 0 warn。
- **布局**：在 1440×900 与 1120×760 下逐页检查 6 个页面，无横向溢出、无越界元素。
- **真实桌面程序（v1.4.0）**：`build.ps1 -Release -Offline -Test` 成功生成 release 可执行文件；启动最终 `dist` EXE，确认真实 WebView2 页面标题为“Ai-WB2 MusicBox 控制台”、版本 v1.4.0、无演示模式提示。通过 WebView2 远程调试在真实 Tauri 页面内调用 `import_music_file`：下载的 MP3 → 385 步 / 约 153.75 秒，WAV → 383 步 / 约 153.2 秒，均返回 `simplified=true`、`truncated=false`；再通过界面文件 `change` 事件导入该 MP3，槽 0 草稿显示 **385 / 512 步 · 未上传**，名称、前 6 步频率 / 时长、导入摘要与长音简化 Toast 均正确。
- **真实下载音频对比（v1.4.0）**：用 `core-tests/examples/import_probe.rs` 解析实际下载的 154 秒《Summer》MP3（6.16 MB）与 8bit WAV（29.58 MB）。旧版（240 步上限）两者均被截断为 240 步、总时长约 40.2 / 40.9 秒、发声音符中位仅 100 / 130 ms；v1.3.0（240 步上限、长音合并）MP3 / WAV 分别为 240 / 239 步、中位 500 ms；v1.4.0（512 步上限）MP3 得到 **385 步、总时长约 153.75 秒、中位 250 ms**，WAV 得到 **383 步、总时长约 153.2 秒、中位 250 ms**，均不再标记截断。`AIWB2_TEST_MP3` 指向该 MP3 的测试通过。WAV 正弦旋律测试验证 440 / 523 / 659 Hz 与休止可被还原。
- **未执行**：本次未把新导入的音频草稿上传到设备做蜂鸣器实机听感验收，也未做真实 Flash 擦写耗时与双路 40 颗灯带 / FHT30-TR 实物联调；BLE 传输与错误路径仍依赖协议说明、编解码测试和 btleplug 0.11.8 API。首次接实物时建议先查看“通信日志”页，并按亮度 ≤30% 试灯。

### 关于 core-tests

本机 GNU 工具链的 `cargo test --lib` 会生成链接 Tauri 的测试 harness，而该 harness 没有嵌入 ComCtl32 v6 清单，Windows 加载器在执行任何测试前报 `STATUS_ENTRYPOINT_NOT_FOUND`。因此将纯协议 / MIDI / 音频导入测试放在独立 `core-tests` crate 中，通过 `#[path = "../../src/..."]` 复用生产源码，既保持测试可直接运行，也不复制实现。界面 / 流程验证用 Chrome 演示桥、真实 Tauri 窗口截图与 WebView2 CDP 端到端测试分别完成。

## 故障排查

| 现象 | 检查 |
|---|---|
| 扫描不到设备 | 设备是否上电且未连接其他主机；Windows 蓝牙是否打开；靠近设备重新扫描；查看日志中的扫描错误 |
| 连接失败 / 初始化超时 | 设备是否被手机占用；重启设备后重连；看日志中哪条 opcode 超时；Flash 写入期间单命令可能需 100–500 ms，程序已给 2000 ms |
| 提示 `SLOT_EMPTY` | 槽 1–9 未上传；槽 0 不会为空（内置或已保存的 `WeWishXmas`） |
| 上传失败 `SEQUENCE_ERROR` | 程序会自动从 `SONG_BEGIN` 整首重试一次；若仍失败，保持连接并重试上传，避免其他工具同时操作设备 |
| 找不到导出目录 | 打开“备份与恢复”，以界面显示的实际导出目录为准（受限环境下会回退到程序旁或临时目录） |
| 导入 MP3 / MIDI 后旋律不准 | 蜂鸣器只能播单音；MIDI 优先用旋律清晰的声部，音频优先用单音乐器 / 口哨 / 清晰哼唱；本机试听后删除多余休止、调整音符；复杂 MP3 可先换 MIDI 或人工编辑 |
| 导入提示没有提取到旋律 | 音频可能过小、纯伴奏 / 鼓点、静音或超过 32 MB；换更清晰片段，或先用 `core-tests/examples/import_probe.rs` 查看摘要；MIDI 确认有非打击乐通道的音符 |
| 灯效没有变化 | 查看“灯效”页同步状态；若停在“有未下发修改”，点击“应用灯效”；确认灯带独立供电与共地 |
| 闹钟未触发或晚触发 | 检查设备时钟（每次上电/复位后需上位机对时）；同一秒多个闹钟仅 index 最小的触发；秒级精度；检查歌曲槽是否为空 |
| 程序启动卡住 / 白屏 | 确认 WebView2 Runtime 已安装；删除程序旁 `aiwb2-data\webview` 或 `%LOCALAPPDATA%\aiwb2-musicbox\webview` 后重试；查看日志页 |

## 许可

MIT，见 [LICENSE](LICENSE)。
