# EtchForge

基于 Rust、Tauri 2、Vue 3 和 TypeScript 的本地磁盘镜像检查与转换工具。发布压缩包内置 `qemu-img` 及其所需动态库，运行时无需安装 EtchForge、QEMU、Node 或 Rust。

## 使用

下载对应平台的压缩包并完整解压。Windows 打开 `EtchForge/EtchForge.exe`，macOS 打开 `EtchForge.app`，Linux 运行 `./EtchForge/etchforge`。移动程序时请保留整个目录。Windows 需要 WebView2 运行时，Linux 需要与 Ubuntu 24.04 兼容的 glibc、GTK 3 和 WebKitGTK 4.1。

1. 选择或拖入一个本地镜像。应用读取分区信息并流式计算所选文件的 SHA-256 和 MD5。容器文件的哈希不代表整条后备链，也不等于还原后的 RAW 哈希。
2. 在「镜像详情」中查看分区、卷标、引导线索和容器元数据，或粘贴预期的 SHA-256 核对。设置中可切换简体中文和 English。
3. 选择输出格式和位置。默认输出到源文件旁的 `converted`，手动选择的目录在本次运行中沿用。完成后可打开输出目录。

只处理来源可信且已停止写入的镜像。容器可能引用外部数据分卷或后备文件，使用前需确认这些文件及其路径。程序对主文件检查大小和修改时间，未锁定整条后备链。文件系统和引导标识仅作提示，不能保证虚拟机可以启动。

| 输入 | 支持范围 |
| --- | --- |
| RAW、IMG、DD、IMA、BIN | 按内容识别，RAW 文件长度必须为 512 字节的整数倍 |
| VMDK、VHD、VHDX、QCOW2、VDI、DMG | 由内置 QEMU 读取，具体取决于其版本和格式能力 |
| ISO 9660、UDF 光盘 | 只检查，不转换为虚拟硬盘 |

| 输出 | 实现 |
| --- | --- |
| ESXi flat VMDK | VMFS 描述符和 `-flat.vmdk`，RAW 输入由 Rust 复制并复核 SHA-256 |
| VHD、VHDX | 固定 VHD 保留源虚拟容量，VHDX 动态分配 |
| QCOW2、VDI、RAW | 由 QEMU 转换 |
| VMDK | monolithicSparse、monolithicFlat、twoGbMaxExtentSparse、streamOptimized |

转换先写到目标目录内的独立暂存目录，再以禁止覆盖的方式移动文件。数据分卷优先，描述符最后提交。取消和正常错误会触发清理。多文件发布无法抵御所有断电或强制终止场景。内置引擎不可用时保留 RAW 和光盘检查、RAW 转 ESXi 功能。

## 在 Mac 上开发和打包

需要 Xcode Command Line Tools、当前 Rust stable、Node.js 24、pnpm 11、Python 3 和 Homebrew QEMU。项目使用 `package.json` 锁定 pnpm 版本。QEMU 仅在构建机上安装，脚本从 `QEMU_IMG_PATH` 或 PATH 选择可信的本机可执行文件。

```sh
brew install qemu
pnpm install --frozen-lockfile
pnpm desktop
```

`pnpm desktop` 先准备 QEMU，再启动 Vite 和 Tauri。日常只改前端时可使用热更新。单独运行 `pnpm dev` 只有 Web 页面，缺少桌面命令。

在 VS Code 中打开仓库根目录，安装 CodeLLDB 并完成 `pnpm install --frozen-lockfile` 后，按 **F5** 选择 **EtchForge (Rust + Tauri)**。启动任务会准备缺失的 QEMU、构建 Vue 页面并编译 Rust 调试程序。F5 将页面嵌入程序，无需另开 Vite 服务。升级本机 QEMU 后可运行 `pnpm prepare:qemu` 刷新缓存。

```sh
pnpm package
python3 scripts/test-bundled.py --archive target/release/bundle/EtchForge.zip
```

产物位于 `target/release/bundle/macos/EtchForge.app` 和 `target/release/bundle/EtchForge.zip`。打包脚本递归收集 Homebrew 动态库、重写加载路径、重新签名，检查是否仍引用 Homebrew，再压缩应用。最低系统版本取 WebView 基线和各 Mach-O 依赖声明的最高值。当前本机 QEMU 11.1.2 对应 macOS 27.0，面向更早系统时需要换用兼容的工具链和依赖并在相应机器上验证。

原型使用 ad-hoc 本地签名，未经 Developer ID 签名和 Apple 公证。公开分发前还需审核 QEMU 与每个运行库的许可、对应源码及构建材料的提供方式。脚本会收集本地可用的许可文本和库清单。参考 [QEMU 许可证说明](https://www.qemu.org/docs/master/about/license.html)。

## 验证

```sh
pnpm prepare:qemu
pnpm build
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked -p etchforge-core
python3 scripts/test-bundled.py
```

核心测试可独立运行。普通 `cargo test` 跳过依赖真实 QEMU 的测试，Python 脚本会启用它们。`--app` 直接使用 Mac 应用包内的可执行文件，无需在测试进程设置动态库搜索路径。

- 用 512 字节和 4 KiB 扇区样本检查 GPT 主备表头、CRC、EFI 分区和 FAT32。容器按有界的 QEMU raw 切片读取，拒绝短读。
- 真实 QEMU 对 10 种输出逐一转换、回读 GPT、核对容量、再转 ESXi 并逐字节比较。
- 16 MiB 固定 VHD 回归覆盖尾部校验和、显式 VPC 识别和原始容量。还覆盖光盘禁转、不足一扇区的尾部、源文件变化、重名和任务取消。

目前未验证真实虚拟机启动、所有后备链、超大磁盘或跨越 2 GB 的分卷边界。

## 通过 GitHub Actions 发布四平台便携压缩包

[发布工作流](.github/workflows/release.yml)仅手动触发。推送代码后，在 GitHub 的 **Actions → Release EtchForge → Run workflow** 选择 `master` 或 `main`，点击 **Run workflow**。**四个平台全部构建并验证成功后，工作流会自动公开 Release。** 运行前请核对上文的签名和许可说明。

工作流从 [Cargo.toml](Cargo.toml) 的 `[workspace.package].version` 读取版本，例如 `0.2.0` 对应 `v0.2.0`，无需手动打标签。同版本已发布时直接跳过构建。发布新版本前，更新工作区版本和 `Cargo.lock`。

| 目标 | 构建依赖 | 产物 |
| --- | --- | --- |
| macOS ARM64 | Homebrew QEMU | ZIP，包含完整的 `.app` |
| Windows x64 | [MSYS2 UCRT64 QEMU image utility](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-qemu-image-util)、binutils、Windows SDK（`mt.exe`）、WebView2 | ZIP，包含可直接运行的 `EtchForge.exe` |
| Linux x64、ARM64 | Ubuntu 24.04 原生 runner、WebKitGTK 4.1、qemu-utils | 各架构 tar.gz，保留执行权限 |

每个平台运行 `pnpm package`，将压缩包解压到临时目录，检查动态库清单并用解压后的 QEMU 运行核心测试。通过后直接上传到同一个 GitHub Release 草稿，例如 `EtchForge-v0.2.0-windows-x64.zip` 和 `EtchForge-v0.2.0-linux-arm64.tar.gz`。工作流不保存 Actions artifacts 或依赖缓存。发布前会核对草稿对应的提交、四个文件名、上传状态和文件大小。

任一平台失败时，草稿保持未公开。可在原运行中选择 **Re-run failed jobs** 补齐压缩包。若要用新提交重发同一版本，先确认并删除旧提交的未发布草稿，或升级版本号。工作流不会混用不同提交的产物，也不会移动已有标签。

Windows 打包时为内置的 `qemu-img` 启用 [UTF-8 进程代码页](https://learn.microsoft.com/en-us/windows/apps/design/globalizing/use-utf8-code-page)，支持 Windows 10 1903 及以上版本的中文路径。目标系统上的图形界面、系统 WebView 和文件权限仍需实机验证。构建脚本仅处理当前 CPU 架构。

## 代码结构

- [crates/etchforge-core](crates/etchforge-core) 包含镜像检查、分区解析、QEMU 适配及事务式暂存，独立于桌面框架。
- [src-tauri](src-tauri) 负责文件选择、拖放、任务互斥、进度通道和取消。前端只能提交格式 ID，不直接执行 shell 或读写镜像。
- [src](src) 包含 Vue 界面、类型定义和双语文案。
- [scripts](scripts) 负责构建时收集运行库、打包和测试。生成的 QEMU 文件不提交到 Git。
- [Cargo.toml](Cargo.toml) 中的工作区版本用于应用、界面及 macOS 包。旧版评估见 [迁移评估](docs/rust-tauri-assessment.md)。
