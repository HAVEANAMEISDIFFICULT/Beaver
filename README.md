# Beaver

[![CI](https://github.com/HAVEANAMEISDIFFICULT/Beaver/actions/workflows/ci.yml/badge.svg)](https://github.com/HAVEANAMEISDIFFICULT/Beaver/actions/workflows/ci.yml)
[![Releases](https://img.shields.io/github/v/release/HAVEANAMEISDIFFICULT/Beaver?include_prereleases)](https://github.com/HAVEANAMEISDIFFICULT/Beaver/releases)

面向 Windows 的影视聚合客户端与独立播放器，采用 Google TV 深色沉浸式界面。

## 主要功能

- **多源影视聚合**：支持 Emby、Jellyfin 与飞牛影视（fnOS），提供首页轮播、媒体库分类浏览、收藏、多服聚合视图与聚合搜索筛选，支持多线路测速与自动切换。
- **独立高清播放器**：内置基于 `libmpv` 的无边框沉浸式播放器，支持硬件解码、HDR 自动输出与普通屏幕优化、Anime4K 实时超分、多音轨与双字幕切换、在线字幕搜索、跳过片头片尾、画中画及无损截图。
- **弹幕与观影同步**：支持 B 站 XML、弹弹play 及自定义弹幕接口，提供弹幕屏蔽过滤与进度条热力图；支持 Trakt / Simkl / WeTrakr 观影记录同步。
- **网络与便携体验**：支持按服务器独立代理、请求身份切换（Hills / Beaver）、本地与 WebDAV 加密备份还原、系统托盘及 `beaver://` 链接唤起；所有数据默认保存在同级 `data\` 目录，开箱即用、不污染系统盘。

## 播放器常用快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Space` | 播放 / 暂停 |
| `←` / `→` | 快退 / 快进 10 秒 |
| 长按 `→` | 临时 2.5x 倍速快进 |
| `↑` / `↓` / `M` | 音量加减 / 静音切换 |
| `[` / `]` 或 `PgUp` / `PgDn` | 上一集 / 下一集 |
| `S` | 跳过片头 / 片尾 |
| `I` | 切换画中画 (PiP) |
| `F` | 切换全屏 |
| `H` | 显示 / 隐藏控制栏 |
| `F12` | 无损 PNG 截图 |

## 下载与使用

前往 [GitHub Releases](https://github.com/HAVEANAMEISDIFFICULT/Beaver/releases) 下载 Windows 便携压缩包，解压后双击运行 `beaver-app.exe` 即可使用。

## 从源码构建

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\fetch_libmpv.ps1
cargo build --workspace --release --locked
powershell -ExecutionPolicy Bypass -File .\scripts\package_portable.ps1 -Profile release -Locked
```

## 许可说明

本项目遵循 Apache-2.0 协议；`libmpv-2.dll` 通过动态加载使用，遵循 LGPL v2.1+ 协议；Anime4K 着色器遵循 MIT 协议。
