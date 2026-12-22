# token-quota-bar

轻量级跨平台（**macOS & Windows**）系统状态栏 / 托盘工具，用 Rust 编写，用于实时查看 **New API / One API** 账号或 API Key 的额度使用情况。

## 功能特性

- **动态圆形进度环**：顶部菜单栏 / 系统托盘直接展示圆形进度环（圆内白色粗体整数百分比，如 `59`），按已用比例自动变色（`< 65%` 亮绿 / `65%–85%` 暖橙 / `≥ 85%` 珊瑚红）
- **美观卡片式菜单**：macOS 点开菜单顶部展示深色圆角进度卡片（46pt 大圆环、套餐名、账号/Key、剩余/已用与圆角水平进度条）；Windows 同步展示圆环托盘图标与带进度条的原生菜单
- **自动兼容两类 Key**：
  - **固定额度 Key**：调用 `/api/usage/token/`，实时轻量查询
  - **无限额度 Key**：自动解析 `/api/log/token` 最新日志中的套餐额度快照，支持识别 `HTTP 429` 与 `Retry-After` 限流退避
- **极简可靠**：隐藏 Dock 图标 / 隐藏 Windows 控制台黑框、单实例锁防重复启动、本地缓存上次结果、支持命令行 `--once` 模式

## 下载安装

前往 [Releases](https://github.com/longer96/token-quota-bar/releases) 页面下载对应系统安装包：

### macOS（Apple Silicon & Intel 通用）

1. 下载并解压 `TokenQuotaBar-macos-universal.zip`，将 `TokenQuotaBar.app` 拖入「应用程序」。
2. 首次打开若系统提示未签名应用，可在终端执行一次解除隔离属性后双击打开：
   ```bash
   xattr -cr /Applications/TokenQuotaBar.app
   open /Applications/TokenQuotaBar.app
   ```
3. 点击菜单栏圆环图标 → **「设置 API Key...」**（首次会自动引导填写服务地址，例如 `https://api.example.com`）。

### Windows（x64）

1. 下载并解压 `token-quota-bar-windows-x64.zip`，双击运行 `token-quota-bar.exe`。
2. 右键系统托盘圆环图标 → **「设置 API Key...」** 与 **「设置服务地址...」**。
3. 如需开机自启，可将 `token-quota-bar.exe` 的快捷方式放入 `shell:startup`。

## 配置与缓存位置

- macOS：`~/Library/Application Support/io.longer96.token-quota-bar/`
- Windows：`%APPDATA%\longer96\token-quota-bar\config\`

目录内保存 `config.json`（macOS/Linux 权限自动设为 `0600`）与 `cache.json`。

## 从源码构建

### macOS

```bash
chmod +x scripts/build-macos.sh
./scripts/build-macos.sh
# 或构建 Universal（arm64 + x86_64）：
# ./scripts/build-macos.sh --universal
open dist/TokenQuotaBar.app
```

### Windows

```powershell
powershell -ExecutionPolicy Bypass -File scripts/build-windows.ps1
.\dist\token-quota-bar.exe
```

### 命令行单次查询

```bash
token-quota-bar --once
# 忽略软冷却立即刷新（仍遵守服务端 429 限流）：
token-quota-bar --once --force
```

## 测试与发布

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

推送 `v*` 标签（例如 `git tag v0.1.0 && git push origin v0.1.0`）即可触发 GitHub Actions 自动构建 macOS Universal 与 Windows x64 安装包并发布 Release。

## License

[MIT](./LICENSE)
