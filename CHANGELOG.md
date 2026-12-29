# 更新日志

## v0.2.1

- 新增 NSIS 安装包 `DesktopHub_0.2.1_x64-setup.exe`：发版资产变为四件套（便携版 exe、安装包、SHA256SUMS.txt、latest.json），SHA256SUMS 覆盖便携版与安装包两项。
- 客户端更新分两类资产：便携版走同目录热替换；安装在 Program Files 或目录不可写时走安装包静默安装并重启，两条路不混。
- 发版自检重试加大，避免资产传播延迟导致误报失败。

## v0.2.0

- 新增检查更新与一键重启更新：设置里可检查 GitHub Releases 新版，启动时静默检查并提示；下载后强制 SHA256SUMS 校验与 PE 版本校验，只升不降，校验通过后一键重启到新版本（同目录换名热替换，失败自动回滚）。
- 发版改走 GitHub Actions：推 `v*` Tag 自动构建单文件 exe、生成 `latest.json` 与 `SHA256SUMS.txt` 并发布 Release。
- 注意：0.1.0 旧版没有更新机制，需手动下载一次本版本，之后即可一键更新。
