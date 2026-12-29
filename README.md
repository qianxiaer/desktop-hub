# Desktop Hub

Windows 桌面收纳整理工具（桌面极简收纳盒）：把桌面上的快捷方式、文件和文件夹按分类收进一个工作台，桌面保持干净，需要时一键启动或原路恢复。

## 功能

- 桌面扫描与待整理收纳：自动发现桌面项目，勾选后批量收纳进分类
- 分类管理：新建、重命名、删除、排序，36 款预设矢量图标可选
- 卡片启动：点击启动应用/打开文件，支持以管理员身份运行、在文件夹中定位、复制路径
- 拖拽收纳：外部文件直接拖入窗口即可收纳
- 搜索与筛选：按名称搜索收纳项
- 失效卡片巡检：检测目标路径已不存在的卡片，确认后清理并把残留快捷方式移入回收站
- 放回桌面：收纳项可原路恢复到桌面
- 吸顶停靠：窗口可停靠屏幕顶部边缘，鼠标靠近滑出
- 系统托盘驻留、全局快捷键唤起、开机自启（可静默启动）
- 外观设置：主题强调色、背景模式、壁纸遮罩暗度
- 单实例运行，重复启动唤起已有窗口
- 检查更新与一键重启更新：设置里检查 GitHub Releases 新版，下载校验后一键重启到新版本（启动时也会静默检查并提示）

## 技术栈

- Rust（edition 2021）+ Slint 1.19 UI
- SQLite（rusqlite，bundled）
- Windows API（windows crate）：托盘、快捷方式解析、图标提取、注册表自启等
- 仅支持 Windows

## 构建与运行

需要 Rust 工具链（Windows 上构建）：

```powershell
cd desktop-hub-rs
cargo run --release
```

打包发布版：

```powershell
cd desktop-hub-rs
cargo build --release
```

产物为 `desktop-hub-rs/target/release/desktop-hub.exe`。构建时会通过 `build.rs` 编译 Slint 界面并嵌入根目录的 `app_icon.ico` 图标。

## 检查更新与发版

- 更新源：GitHub Releases `qianxiaer/desktop-hub`，客户端读 `releases/latest/download/latest.json`，资产必须与同 Tag 的 `SHA256SUMS.txt` 校验一致且 PE 内嵌版本等于目标版本才允许更新；只升不降。
- 两种形态：便携版 `desktop-hub.exe` 下载到同目录暂存文件，校验通过后换名热替换并拉起新进程，旧进程退出后新进程清理 `.old` 残留；NSIS 安装包 `DesktopHub_<版本>_x64-setup.exe` 安装到 Program Files，更新时下载安装包校验后静默安装并重启。程序装在 Program Files 或所在目录不可写时自动走安装包流程。
- 旧版本（0.1.0）没有更新机制，需手动下载一次 0.2.0 之后的版本，之后即可一键更新。
- 发版：升 `desktop-hub-rs/Cargo.toml` 版本、更新 `CHANGELOG.md`，合并后推 `vX.Y.Z` Tag，GitHub Actions（`.github/workflows/release.yml`）在 Windows 上构建便携版 exe 与 NSIS 安装包、PE 版本校验、生成 `latest.json`+`SHA256SUMS.txt` 并发布 Release 四件套；禁止重跑旧 Tag 降级 latest。

## 数据存放

默认在「文档\DesktopHub\」下：`desktophub.db` 为分类与收纳记录数据库，`Storage\` 为收纳文件存放目录。可通过环境变量 `DESKTOPHUB_DATA_DIR` 指定其他数据目录。

## 目录结构

```
desktop-hub-rs/        Rust 版源码（现行版本）
  src/main.rs          主程序与界面逻辑
  src/db.rs            SQLite 数据层（分类/收纳项/设置）
  src/win_sys.rs       Windows 系统集成（扫描、收纳、恢复、图标、自启）
  src/tray_ipc.rs      系统托盘、单实例、全局快捷键
  src/theme.rs         主题与图标预设
  ui/app.slint         Slint 界面定义
app_icon.ico           应用图标（构建时嵌入）
prototype/             界面 HTML 原型
```

## 迁移说明（2026-12-28）

本仓库由自建 Gitea 迁移到 GitHub，为代码快照，完整提交历史保留在 Gitea 备份中。旧版 Python（PyQt6）实现已移除，现行版本为 Rust 版（`desktop-hub-rs/`）。`app_icon.ico` 为二进制文件，快照推送时需另行补回，否则构建出的程序没有图标（不影响功能）。
