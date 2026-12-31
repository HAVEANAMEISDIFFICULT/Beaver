# Beaver（HillsLite v1.7.3 纯 Rust 完全复刻）架构与实施方案

> [!IMPORTANT]
> 本方案基于对参考包 `HillsLite-v1.7.3.zip` 的静态结构分析及前期完整需求对齐制定。目标是在 **Windows 桌面端**使用 **全纯 Rust（零 WebView、零 Qt6、零 Flutter）** 体系，打造名为 **Beaver** 的桌面端影视聚合客户端与高性能播放器，1:1 复刻原版全部核心功能与交互路径，并在渲染性能、内存占用、包体体积与视觉质感上实现全面升级。

---

## 一、项目定位与原版组件对标总览

### 1.1 已锁定的核心设计决策

| 维度 | 最终决策 |
| :--- | :--- |
| **产品命名** | **Beaver**（二进制 `beaver-*.exe`、URL Scheme `beaver://`、配置目录 `%LOCALAPPDATA%\Beaver`） |
| **目标平台** | 仅 Windows 桌面端（Windows 10 1903+ / Windows 11，优先 `x86_64`，架构兼容 `ARM64`） |
| **技术栈** | 全纯 Rust Cargo Workspace + **GPUI (`gpui-kit` / `gpui-component`)** + **`libmpv` (`vo=gpu-next` + `libplacebo`)** |
| **进程架构** | **双进程分离**（主客户端 `beaver-app.exe` + 独立播放器 `beaver-player.exe`，Named Pipe 双向通信，进程级崩溃隔离） |
| **数据源协议** | **Emby + Jellyfin + 飞牛影视 (fnOS)** 三大源全覆盖（多服务器聚合、多线路测速/热切/故障转移、STRM 直链） |
| **播放器特性** | **一期拉满**：HDR10/HDR10+ 原生直通、杜比视界 P5 色调映射、Anime4K 全套着色器、ASS 双字幕与在线搜字幕、开放协议/自定义源高刷弹幕与热力图、磁盘缓存与预加载、跳过片头片尾、缩略图预览、外调 MPV/PotPlayer 及进度回传 |
| **同步与存储** | **完全去商业化**（无内购/无闭源云后端）；全量支持 **Trakt / Simkl / WeTrakr**；本地 **SQLite**（DPAPI 加密凭证）+ **WebDAV / 加密 JSON** 配置迁移 |
| **UI/UX 风格** | 页面结构与交互路径 **1:1 复刻原版**，视觉层基于 **Windows 11 Mica/Fluent + 动态封面取色** 原生升级 |
| **周边与管理** | 完整桌面生态（按服 HTTP/SOCKS5 代理分流、系统托盘、防休眠、URL Scheme、SMTC、崩溃捕获、自动更新）+ 媒体库服务端管理；**不含离线视频下载** |

### 1.2 原版产物与纯 Rust 复刻映射表

| 原版组件 (`HillsLite-v1.7.3.zip`) | 原版实现 | Beaver 纯 Rust 复刻映射 | 架构收益 |
| :--- | :--- | :--- | :--- |
| `HillsLite.exe` + `flutter_windows.dll` + `app.so` | Flutter Windows (Dart) | `beaver-app.exe` (Rust + GPUI + `gpui-component`) | 彻底去除 Dart VM/Skia 重复栈，原生 DirectX 渲染，启动更快、内存更低 |
| `data/player/HillsPlayer.exe` + Qt6 (100MB+ DLL) | C++ / Qt6 QML + FluentUI + QWindowKit + `libmpv` | `beaver-player.exe` (Rust + Win32 `HWND` `libmpv` + GPUI 透明 OSD/弹幕层) | **省去 100MB+ Qt6 依赖**，主/播共享 Rust 模型与主题代码，同享满血 HDR 与崩溃隔离 |
| `data/player/HillsDiskCacheCleaner.exe` | 独立 C++ 工具 | `beaver-cache-cleaner.exe` | 异步扫描与 LRU 配额清理，防主程序退出时磁盘锁阻塞 |
| `data/player/HillsCrashReporter.exe` | 独立 C++ 崩溃上报器 | `beaver-crash.exe`（本地 minidump + 脱敏日志诊断打包，无第三方商业上报） | 离线可查崩溃堆栈，定位显卡驱动/`libmpv` 问题 |
| `HillsUpdater.exe` | 商业自更新器 | `beaver-updater.exe`（对接 GitHub Releases + SHA-256 校验与静默热替换） | 零服务端运维成本、安全可控 |
| `rhttp.dll` / `platform_proxy_plugin.dll` | Rust HTTP + 代理插件 | 原生 `reqwest` (`rustls` / HTTP3) + Windows WinHTTP 系统代理嗅探 | 零 FFI 桥接损耗，支持按服务器粒度分流代理 |
| `sqlite3.dll` + `drift` | Dart Drift SQLite | `sqlx` (SQLite bundled, WAL 模式) + Windows DPAPI 凭证加密 | 编译期 SQL 校验、类型安全、凭证加密落盘 |
| `assets/scripts/hills_*.lua` | MPV Lua 进度回传 & 飞牛字幕脚本 | 内置同协议 `beaver_*.lua` 脚本资源，供外调独立 MPV 复用；内置播放器直接走 Rust `libmpv` API | 兼容原版外调生态，内嵌无需 Lua 绕路 |
| `windows_iap_plugin.dll` / `supabase_common` | 微软商店内购 / 商业云后端 | **完全移除**，以 WebDAV / 加密 JSON 备份替代配置同步 | 彻底开源自由、无商业锁定 |

---

## 二、总体系统架构设计

### 2.1 双进程整体架构图

```mermaid
flowchart TB
    subgraph MainProc["主进程：beaver-app.exe (Rust + GPUI)"]
        UI["GPUI 视图层 (海报墙 / 详情页 / 聚合搜索 / 媒体库管理 / 设置)"]
        Theme["设计系统 & 动态封面取色 (Win11 Mica / HCT 调色板)"]
        Domain["核心业务层 (聚合引擎 / 多线路测速 / 播放队列 / 追剧同步器)"]
        Providers["MediaProvider 适配层 (Emby / Jellyfin / 飞牛 fnOS)"]
        Net["网络与代理层 (reqwest + 按服代理分流 + STRM 解析)"]
        DB["本地存储层 (SQLite WAL + DPAPI 密钥库 + 图片磁盘/纹理缓存)"]
        Desktop["Windows 桌面集成 (托盘 / URL Scheme / 自动更新 / WebDAV 备份)"]
        IPC_Client["Named Pipe JSON-RPC 客户端 & 进程守护"]
        ExtLaunch["外部播放器启动器 (MPV Lua 管道监控 / PotPlayer)"]

        UI --> Domain
        UI --> Theme
        Domain --> Providers --> Net
        Domain --> DB
        Domain --> IPC_Client
        Domain --> ExtLaunch
        Desktop --> DB
    end

    subgraph PlayerProc["独立播放器进程：beaver-player.exe (Rust + libmpv + GPUI)"]
        IPC_Server["Named Pipe JSON-RPC 服务端"]
        HostWin["原生 Win32 宿主窗口 (Frameless / 全屏 / 画中画 / DPI / SMTC / 防休眠)"]
        MPV["libmpv 核心 (vo=gpu-next + libplacebo + D3D11/Vulkan + Anime4K + libass)"]
        Overlay["GPUI 透明置顶叠加层 (OSD 控制条 / 选集字幕面板 / 缩略图 / 高刷弹幕引擎)"]
        Danmaku["弹幕调度器 (弹弹play / 自定义 danmu_api / 热力图 / 屏蔽词 / 轨道防撞)"]
        SubSearch["在线字幕 & 飞牛独立 Header 字幕注入"]
        DiskCache["流式磁盘缓存 & 下一集预加载器 (demuxer-cache-dir)"]

        IPC_Server <--> MPV
        IPC_Server <--> Overlay
        HostWin --- MPV
        HostWin -. "Win32 随动绑定 & 透明合成" .-> Overlay
        Overlay <--> Danmaku
        MPV <--> SubSearch
        MPV <--> DiskCache
    end

    subgraph AuxTools["独立轻量辅助进程"]
        Cleaner["beaver-cache-cleaner.exe (磁盘缓存配额清理)"]
        Crash["beaver-crash.exe (Minidump 捕获与诊断导出)"]
        Updater["beaver-updater.exe (GitHub Releases 差量/全量更新)"]
    end

    IPC_Client <== "Windows Named Pipe (\\.\pipe\beaver_ipc_{session_id})" ==> IPC_Server
    MainProc -. "后台调度" .-> Cleaner
    PlayerProc -. "异常捕获" .-> Crash
    MainProc -. "启动检查" .-> Updater
```

### 2.2 核心渲染合成机制（Win32 + `libmpv` + GPUI 透明层）

为了在**全纯 Rust** 下同时拿下 **Windows 满血 HDR10/HDR10+ 直通、杜比视界 P5、Anime4K 零拷贝性能** 以及 **120/144Hz 丝滑 GPUI 弹幕与现代控制栏**，播放器采用**双层 Win32 窗口绑定模型**：

1. **底层视频窗口（Host Window）**：
   - 由 Rust 直接通过 `windows` crate 创建原生 Win32 窗口（支持 Per-Monitor DPI v2、真全屏与置顶画中画）。
   - 将其 `HWND` 传入 `libmpv` 的 `wid` 选项，并启用 `vo=gpu-next`、`gpu-api=d3d11`（可选 `vulkan`）、`hwdec=auto-safe`、`target-colorspace-hint=yes`。
   - 视频帧直接由显卡 SwapChain 呈递到桌面合成器（DWM），**零 CPU/GPU 纹理二次拷贝**。
2. **顶层 GPUI 透明叠加窗口（Overlay Window）**：
   - 在同一播放器进程内创建一个与 Host Window 严格同位置、同尺寸、设为 `Owned Window`（`GWLP_HWNDPARENT = host_hwnd`）的透明 GPUI 窗口（背景 Alpha = 0，DirectComposition 合成）。
   - **关键同步机制**：在 Host Window 的 `WndProc` 中监听 `WM_WINDOWPOSCHANGED`、`WM_SIZE`、`WM_MOVE`、`WM_DPICHANGED`，异步同步 Overlay 窗口几何，避免跨线程死锁与拖动抖动。
   - **鼠标穿透与热区命中**：纯弹幕模式下开启 `WS_EX_TRANSPARENT` 让点击/双击全屏/滚轮调音量直达 Host Window；OSD 展开时关闭穿透，由 GPUI 接管按钮交互。
   - **键盘焦点统一**：Host 与 Overlay 共享快捷指令分发器，空格暂停、方向键快进、F 全屏、H 切换 OSD 行为完全一致。

---

## 三、Cargo Workspace 结构与核心 Crate 选型

```text
beaver/
├── Cargo.toml                      # Workspace 配置 & 统一依赖版本锁
├── assets/shaders/                 # Anime4K 39 个 GLSL 着色器
├── runtime/                        # 本地动态库 libmpv-2.dll（不入库）
├── crates/
│   ├── beaver-core/                # 统一领域模型、播放会话、Anime4K 预设、配置结构
│   ├── beaver-ipc/                 # Windows Named Pipe 传输层 + JSON-RPC 2.0 协议契约
│   ├── beaver-mpv/                 # libmpv C-API 动态加载安全封装、属性观察、着色器链
│   ├── beaver-win32/               # Win32 宿主窗口、Overlay 随动/穿透、防休眠、DPAPI
│   ├── beaver-storage/             # [M1] SQLite (sqlx) Schema、迁移、缓存、WebDAV/JSON 备份
│   ├── beaver-net/                 # [M1] reqwest 客户端池、按服务器代理路由、测速、STRM 解析
│   ├── beaver-provider/            # [M1] MediaProvider trait、聚合与多线路故障转移
│   │   ├── provider-emby/          # [M1] Emby REST API & 媒体库管理适配
│   │   ├── provider-jellyfin/      # [M1] Jellyfin API & Intro Skipper / Trickplay 适配
│   │   └── provider-fnos/          # [M1] 飞牛影视 (fnOS) 私有协议隔离适配
│   ├── beaver-sync/                # [M3] Trakt / Simkl / WeTrakr OAuth2 同步状态机
│   ├── beaver-danmaku/             # [M2] 弹弹play / danmu_api / 本地 XML、屏蔽词、热力图
│   ├── beaver-subtitles/           # [M2] 在线字幕搜索与下载
│   └── beaver-ui-kit/              # [M1] GPUI 共享主题引擎、HCT 动态取色与通用组件
└── bins/
    ├── beaver-app/                 # 主客户端二进制 (beaver-app.exe)
    ├── beaver-player/              # 独立播放器二进制 (beaver-player.exe)
    ├── beaver-cache-cleaner/       # [M2] 独立磁盘缓存清理器 (beaver-cache-cleaner.exe)
    ├── beaver-crash/               # [M4] 崩溃捕获与诊断导出工具 (beaver-crash.exe)
    └── beaver-updater/             # [M4] GitHub Releases 自动更新器 (beaver-updater.exe)
```

### 核心第三方 Rust Crate 选型

| 领域 | 推荐选型 | 说明 |
| :--- | :--- | :--- |
| **GUI 框架** | `gpui-kit` (`1.2.0`) | 内含匹配的 `gpui 0.3.0` + `gpui_platform 0.3.0` + `gpui-component 1.2.0` + `gpui-kit-assets 1.2.0` |
| **异步运行时** | `tokio` | 网络、Named Pipe IPC、预加载、同步队列统一调度 |
| **播放器内核** | `libloading` 动态加载 `libmpv-2.dll` | 严格遵循 LGPL v2.1+，支持用户自行替换新版 DLL |
| **网络与代理** | `reqwest` (`rustls-tls`, `socks`) + WinHTTP | 原生 HTTP/SOCKS5 代理与按服分流 |
| **本地数据库** | `sqlx` (SQLite, WAL) | 编译期/自动迁移与类型安全 |
| **Windows API** | `windows` (`0.62`) | 与 `gpui 0.3.0` 同版本，覆盖 DWM Mica、Named Pipe、DPAPI、SMTC、防休眠 |
| **崩溃与日志** | `tracing` + `tracing-subscriber` | 结构化日志与诊断输出 |

---

## 四、主程序 ↔ 独立播放器 IPC 与生命周期设计

- **通信管道**：`\\.\pipe\beaver_ipc_{session_id}`，4 字节小端 `u32` 长度前缀 + UTF-8 JSON-RPC 2.0 报文（单帧上限 4MB），启动时通过随机 `auth_token` 完成握手校验。
- **App → Player**：`HandshakeAck`、`PlayLoad(PlaySessionPayload)`、`Control(PlayerControlCommand)`、`Ping`。
- **Player → App**：`Handshake`、`Ready { mpv_version }`、`ProgressTick(PlaybackStateSnapshot)`、`PlayerError`、`PlaybackStopped`、`Pong`。
- **进程崩溃隔离与自愈**：主程序监听 `beaver-player.exe` 退出码；非 0 退出或管道意外断连时保存最后已知 `position_sec`，弹出恢复提示卡，支持一键从断点恢复播放，主程序本身零崩溃。
- **外部播放器集成（M3）**：复用 `beaver_external_reporter.lua` 进度回传协议对接独立 MPV，并为 PotPlayer 提供仅监听 `127.0.0.1` 的轻代理 Header 补齐。

---

## 五、分阶段实施路线图

- **M0：底层技术扫雷原型（当前阶段）**
  - 完成 Rust/MSVC 环境、Beaver Cargo Workspace 与 `docs/ARCHITECTURE.md`；
  - 验证 `beaver-app`（GPUI + Win11 Mica + 中文 IME + 崩溃恢复）↔ Named Pipe IPC ↔ `beaver-player`（Win32 `libmpv` `vo=gpu-next` HDR + GPUI 透明弹幕/OSD 层）。
- **M1：存储、网络、三大数据源与主界面骨架**
  - SQLite + DPAPI、按服代理分流、`provider-emby` / `provider-jellyfin` / `provider-fnos`、聚合首页/海报墙/详情页/聚合搜索。
- **M2：满血独立播放器与高阶观影特性**
  - 完整 OSD、HDR/杜比视界、Anime4K 预设管理与自定义 `mpv.conf`、ASS 双字幕与在线搜字幕、弹弹play/`danmu_api`/XML 弹幕与热力图、磁盘缓存与下一集预加载、跳过片头片尾、Trickplay 缩略图、SMTC。
- **M3：外调播放器、第三方同步与媒体库管理**
  - 外调 MPV/PotPlayer、Trakt/Simkl/WeTrakr OAuth2 实时 Scrobble 与离线重试队列、Emby/Jellyfin 媒体库管理、WebDAV 与加密 JSON 配置备份。
- **M4：桌面生态完善、稳定性压测与发布打包**
  - 系统托盘、`beaver://` URL Scheme、`beaver-crash.exe`、`beaver-updater.exe`、端到端压测与 Windows 便携包/安装包产出。

---

## 六、开源合规与安全原则

1. `libmpv-2.dll` 仅动态加载（LGPL v2.1+），不静态链接，允许用户自由替换。
2. 所有敏感凭证（服务器 Token、OAuth Token、WebDAV 密码）均使用 Windows DPAPI 加密落盘。
3. Named Pipe 服务端强制校验一次性 `auth_token`，避免未授权进程注入播放指令。
