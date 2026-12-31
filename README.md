# Beaver

[![CI](https://github.com/HAVEANAMEISDIFFICULT/Beaver/actions/workflows/ci.yml/badge.svg)](https://github.com/HAVEANAMEISDIFFICULT/Beaver/actions/workflows/ci.yml)
[![Releases](https://img.shields.io/github/v/release/HAVEANAMEISDIFFICULT/Beaver?include_prereleases)](https://github.com/HAVEANAMEISDIFFICULT/Beaver/releases)

面向 Windows 桌面端的 **全纯 Rust** 影视聚合客户端与高性能播放器（零 WebView、零 Qt6、零 Flutter），采用统一的 **Google TV (Material You Dark)** 视觉体系。

## 功能里程碑（M0 – M4 全部闭环）

- **M0 双进程底座**：`beaver-app.exe` 主客户端与 `beaver-player.exe` 独立播放器通过 Windows Named Pipe JSON-RPC 2.0 双向通信，崩溃进程级隔离并保留断点。
- **M1 多源聚合与现代 UI**：Emby / Jellyfin / 飞牛影视 (fnOS) 三源统一抽象、多线路并发测速/热切/自动故障转移、按服务器代理分流、STRM 302 跨域剥离令牌、SQLite (WAL) + Windows DPAPI 凭证加密、绿色便携零 C 盘目录 (`data\`)、Google TV 首页/详情页/双栏设置页。
- **M2 满血独立播放器与高阶生态**：
  - 无边框暗色沉浸式窗口（3s 自动隐藏、拖拽移动、画中画 PiP、无损截图 `F12`、长按 `→` 2.5x 倍速）
  - 音轨 / 主字幕 / 双字幕（副字幕）热切、字幕偏移/缩放、ASS 特效保护、在线搜字幕与一键热加载
  - Anime4K 超分着色器热切、HDR 自动直通 / SDR 色调映射、硬件解码热切、线路带进度热切
  - 跳过片头 / 片尾 (`S`)、选集抽屉、下一集智能预加载、独立 `beaver-cache-cleaner.exe`
  - 全新 `beaver-danmaku` 弹幕引擎（B 站 XML / 弹弹play / 自定义 `danmu_api`）、正则与屏蔽过滤、三轨防碰撞渲染、96 槽位进度条密度热力图
  - Windows 原生 SMTC 系统媒体控制与媒体键联动、Trickplay 元数据打通
- **M3 外调、同步、管理与加密备份**：
  - 外部 MPV 双 Lua 脚本进度回传与独立 Header 字幕挂载
  - PotPlayer 联动与 `LocalHeaderProxy`（`127.0.0.1` 轻量本地反向代理 + Range 透传）
  - `beaver-sync`：Trakt / Simkl / WeTrakr 自动 Scrobble（DPAPI 加密 + 指数退避离线 Outbox 重试队列）
  - Emby / Jellyfin 服务端管理：扫描媒体库、刷新元数据、编辑标题简介、删除外挂字幕
  - PBKDF2-HMAC-SHA256 + SHA-256-CTR + HMAC-SHA256 Encrypt-then-MAC 本地与 WebDAV 加密备份还原
- **M4 桌面生态完善与发行打包**：
  - Windows 原生系统托盘（常驻 / 唤醒 / 打开设置 / 退出自动清理）
  - 免管理员 `beaver://` URL Scheme（`play` / `detail` / `search` / `settings`）
  - 全局 Panic 钩子与 `beaver-crash.exe` 本地脱敏 ZIP 诊断包打包器（零商业上报）
  - `beaver-updater.exe`（GitHub Releases + 严格 SHA-256 校验，损坏自动删除）
  - `scripts/package_portable.ps1` 一键绿色便携压缩包构建脚本

## Workspace 结构（15 个 Crate / Binary）

- **库（`crates/`）**：
  - `beaver-core`：统一领域模型、配置、便携路径与 Panic 钩子
  - `beaver-ipc`：Windows Named Pipe 双向全双工 JSON-RPC 2.0 传输层
  - `beaver-mpv`：`libmpv-2.dll` 动态加载（LGPL v2.1+）与音字/画质/截图封装
  - `beaver-win32`：Win32 宿主窗口、Overlay 穿透联动、PiP、SMTC、DPAPI、托盘与 URL Scheme
  - `beaver-storage`：SQLite (WAL) 仓库、图片 LRU 缓存、DPAPI 同步账本与认证加密备份
  - `beaver-net`：按服代理池、多线路测速、STRM 解析与本地 `LocalHeaderProxy`
  - `beaver-provider`：Emby / Jellyfin / 飞牛适配器、故障转移、聚合、远程字幕与 Admin Ops
  - `beaver-danmaku`：B 站 XML / 弹弹play / `danmu_api`、屏蔽过滤与密度热力图
  - `beaver-sync`：Trakt / Simkl / WeTrakr Scrobble 与 WebDAV 加密备份客户端
  - `beaver-ui-kit`：Google TV 深色视觉令牌、封面取色与渐进模糊工具
- **可执行文件（`bins/`）**：
  - `beaver-app.exe`：主客户端
  - `beaver-player.exe`：独立 `libmpv` + GPUI 透明弹幕/OSD 播放器
  - `beaver-cache-cleaner.exe`：独立流式磁盘缓存 LRU / 超龄清理器
  - `beaver-crash.exe`：本地脱敏崩溃诊断 ZIP 打包器
  - `beaver-updater.exe`：GitHub Releases 开源自动更新器

## 播放器快捷键速查

| 快捷键 | 功能 |
| :--- | :--- |
| `Space` | 播放 / 暂停 |
| `←` / `→` | 快退 / 快进 10 秒 |
| 长按 `→` | 临时 2.5x 倍速快进（松开恢复） |
| `↑` / `↓` / `M` | 音量加减 / 静音切换 |
| `[` / `]` 或 `PgUp` / `PgDn` | 上一集 / 下一集 |
| `S` | 跳过当前片头 / 片尾 |
| `I` | 切换画中画 (PiP) |
| `F` | 切换全屏 |
| `H` | 显示 / 隐藏控制栏 |
| `F12` | 无损 PNG 截图（保存至 `data\screenshots\`） |

## 便携数据目录

Beaver 默认将所有运行时数据存放于安装目录同级的 `data\`（开发模式下为工作区根目录 `data\`），若所在目录不可写（如 `Program Files`）则自动回退至 `%LOCALAPPDATA%\Beaver`：
- `data\beaver.db`：SQLite 数据库（凭证与密钥经 Windows DPAPI 加密）
- `data\cache\{images,mpv,subtitles}`：封面 / 流式视频 / 在线字幕缓存
- `data\screenshots\`：无损截图
- `data\backups\`：加密备份快照
- `data\scripts\`：外调 MPV Lua 脚本
- `data\crashes\`：本地 Panic 日志与诊断包

## 构建与打包

```powershell
# 1. 首次拉取运行时 libmpv-2.dll（LGPL 动态库，不纳入源码仓库）
powershell -ExecutionPolicy Bypass -File .\scripts\fetch_libmpv.ps1

# 2. 全工作区构建与单元测试
cargo build --workspace --locked
cargo test --workspace --locked

# 3. 启动主客户端
cargo run -p beaver-app

# 4. 打包 Windows 绿色便携发行包（输出 dist\Beaver-v0.1.0-win64-portable.zip 及 SHA256SUMS.txt）
powershell -ExecutionPolicy Bypass -File .\scripts\package_portable.ps1 -Profile release -Locked -Version 0.1.0
```

### GitHub Actions 自动构建与发布

- 推送到 `main` 分支或发起 PR 会自动触发 `CI` 工作流：拉取 `libmpv-2.dll` → 运行测试 → 编译 Release → 上传便携包 Artifact（保留 14 天）。
- 推送 `v*` 标签会自动触发 `Release` 工作流并发布至 [GitHub Releases](https://github.com/HAVEANAMEISDIFFICULT/Beaver/releases)（附带 `SHA256SUMS.txt`）：
  ```powershell
  git tag v0.1.0
  git push origin v0.1.0
  ```

## 开源合规说明

- `libmpv-2.dll` 全程动态加载，遵循 **LGPL v2.1+** 协议，用户可自行替换为任意 ABI 兼容的新版构建。
- Anime4K 着色器遵循 **MIT** 协议。
