# EtchForge 用 Rust + Tauri 2 重构与跨平台发布评估

评估基线为 `0d5688e`、EtchForge 0.1.0，范围为通过 GitHub Releases 分发桌面应用。本文保留迁移前的调研结果。当前实现与验证方法见[项目说明](../README.md)。

## 建议

**先修复镜像回读，再按目标决定是否重写。** 如果目标是让三大桌面系统的用户方便安装，沿用 Avalonia 并补齐安装包、签名和安装后验证，成本更低。如果计划长期维护独立 Rust 镜像库、提供 CLI 或采用 Web UI，值得先做一个可随时停止的 Tauri 原型。

| 决策依据 | 保留 .NET 10 + Avalonia 12 | Rust + Tauri 2 |
| --- | --- | --- |
| 四个现有发布目标 | 已成功构建发布，需补安装验证 | 可沿用原生 runner，须重新验证安装和运行依赖 |
| 用户安装依赖 | 当前 Release 已自包含 .NET，完整格式支持另需 QEMU | 依赖平台 WebView，完整格式支持仍需 QEMU |
| 镜像转换速度 | 原生路径以读写和哈希为主，其他路径调用 QEMU | 继续用同一 QEMU 时，没有证据表明换壳会加快转换 |
| 下载体积与内存 | 需要按实际发行包和运行进程测量 | 有机会减少应用自身的下载量，离线 WebView2、QEMU 和 WebView 子进程需纳入比较 |
| 维护成本 | 复用已有业务逻辑、UI 和测试 | 获得独立核心库，需维护 Rust、前端、IPC 和三种 WebView 环境 |

## 当前发布能力

[该提交的 GitHub Actions 记录](https://github.com/MatinxHT/EtchForge/actions/runs/37118369992)显示版本检查、四项构建和发布均成功。[Release 工作流](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/.github/workflows/release.yml)实际生成 Windows x64 ZIP、macOS ARM64 的 .app ZIP、Linux x64 和 ARM64 的 tar.gz。它检查产物存在和版本标签，但没有执行烟测，也没有在干净系统里安装启动。macOS [打包脚本](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/scripts/package-macos.sh)使用 ad-hoc 签名，Windows 工作流没有显式代码签名。

项目约 1,877 行应用 C#/AXAML，另有 286 行烟测，均含空行和注释。可复用图标、文案、格式参数、测试样本生成逻辑、交互规则和发布流程。Avalonia 视图、MVVM、桌面接口、服务实现和 Headless UI 断言均需移植或替换。风险集中在镜像正确性和文件操作。

## 本机实测与优先修复项

环境为 macOS ARM64、.NET SDK 10.0.401、qemu-img 11.1.2。仓库 Release 模式烟测通过，含 1260 × 540 无头界面渲染。另在临时目录直接编译仓库 Models 和相关 Services，用真实 QEMU 调用检查和转换服务。结果仅代表本机版本和合成样本。

### 1. 容器回读会把有效 GPT 误报为损坏

复用[烟测](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/tests/EtchForge.Smoke/Program.cs)里的 `CreateGptImage()`，将完整的 2 MiB 样本保存为 `test.raw`，经现有转换服务分别生成 ESXi flat VMDK、VHDX、QCOW2。三个产物的 `qemu-img compare` 均显示虚拟磁盘内容相同。原始镜像被识别为 GPT、CRC 正常、FAT32，三个产物重新导入均显示 MBR 和“发现保护 MBR，但 GPT 表头无效或缺失”。

[VirtualDiskReader.cs](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/Services/VirtualDiskReader.cs#L28-L52) 为容器的每次区间读取启动一次 `qemu-img dd`，短读后仍返回补零的缓冲区。可在空临时目录中对上述样本执行以下命令复核。

```sh
qemu-img convert -f raw -O qcow2 test.raw test.qcow2
qemu-img compare -f raw -F qcow2 test.raw test.qcow2
qemu-img dd -f qcow2 -O raw bs=512 skip=1 count=1 if=test.qcow2 of=one.bin
qemu-img dd -f qcow2 -O raw bs=512 skip=1 count=2 if=test.qcow2 of=two.bin
wc -c one.bin two.bin
head -c 8 two.bin
```

本机第一条 dd 返回成功却输出 0 字节，第二条输出 512 字节，开头为 `EFI PART`，与 RAW 的第二个扇区逐字节相同。烟测替身使用 [系统 /bin/dd](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/tests/EtchForge.Smoke/Program.cs#L82-L92)，无法覆盖这个差异。

**修复标准**：对有效范围严格检查返回长度，短读明确报读取失败。通过已知样本验证支持的 QEMU 版本对偏移和长度的实际处理，覆盖远端备份 GPT、4 KiB 扇区和非对齐读取。避免把本机的 count 调整直接套用到所有版本或对大偏移产生无界临时文件。先保证正确，再评估合并相邻读取、缓存已读扇区以降低启动进程的次数。

### 2. 固定 VHD 回读存在格式和容量偏差

另用 16 MiB、含有效 MBR 和 FAT32 标记、末字节非零的 RAW，在含中文和空格的目录生成全部 10 种输出。指定目标格式后，常规 `qemu-img compare` 均报告逻辑内容一致，其中 VHD 另报容量不一致。常规比较允许尾部额外零区，必须单独检查虚拟容量。这轮未验证虚拟机启动或真实多分卷边界。

| 检查项 | 本机观测值 |
| --- | ---: |
| RAW 源容量 | 16,777,216 字节 |
| 按当前固定 VHD 参数生成后，指定 `-f vpc` 的虚拟容量 | 16,781,312 字节 |
| 自动探测为 RAW，返回文件长度 | 16,781,824 字节 |
| 试用 `subformat=fixed,force_size=on` 后，指定 `-f vpc` 的虚拟容量 | 16,777,216 字节 |

最后一项仍被自动识别为 RAW。应分别处理[输出参数](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/Models/OutputFormat.cs#L14)和[输入探测](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/Services/VirtualDiskReader.cs#L62)。建议自动探测为 RAW 时检查有效 VHD 尾部结构和校验，再以显式 VPC 模式复核，避免仅信扩展名。调整容量参数前要验证目标虚拟化软件对固定 VHD 的兼容性。其他容器也需独立检查磁盘内容、容量、分区与文件系统。

## 推荐的迁移边界

1. **独立 Rust 核心库**。提供按偏移读取、检查、转换、取消和发布接口，不依赖 Tauri。保留 RAW/ISO 无 QEMU 检查、ISO 禁止转硬盘、RAW 到 ESXi 双文件、SHA-256 与 MD5 流式计算和复制时复核。分别表示容器文件大小、虚拟容量、实际占用和源文件哈希。分区解析使用有界分配和检查溢出的算术，保留主备 GPT、CRC、EBR 循环与范围检查。
2. **QEMU 适配层**。复用现有 10 种格式的参数映射，探测版本与能力。延续 `QEMU_IMG_PATH`、PATH、Homebrew 路径，增加可保存的手动选择并显示实际路径与版本。固定程序和参数列表，限制不受信任镜像引用外部后备文件的范围。并行消费标准输出与错误，限制日志长度，取消时终止并等待子进程退出后再清理。
3. **写入及发布**。延续[转换服务](https://github.com/MatinxHT/EtchForge/blob/0d5688ec158b2f5242ff5fe01ae89c3dc7a70e9d/Services/ConversionService.cs#L43-L83)在目标目录暂存、数据分卷先发布、描述符最后发布、失败只撤回本次产物的规则。不能直接用“检查存在后再调用 [std::fs::rename](https://doc.rust-lang.org/std/fs/fn.rename.html)”实现防覆盖，因为并发创建的目标可能被替换。采用平台支持的排他提交方式，多文件集合仍需处理崩溃残留。源文件和后备链变更、磁盘写满、外接盘断开、关闭窗口均需测试。
4. **Tauri 与前端**。Rust 负责文件选择结果、路径校验、任务 ID 和状态。前端仅提交受限的格式 ID、任务和选择句柄，用 [Channel](https://v2.tauri.app/develop/calling-rust/#channels) 节流传回进度和摘要。镜像字节不进入 WebView，64 位偏移和容量用十进制字符串跨 IPC。禁止网页任意执行 shell。主界面、详情、设置可共用一套 TypeScript UI，保留中英切换、哈希比对与复制、打开目录。兼容旧版 `EtchForge/settings.json` 和 `app.etchforge.desktop` 标识。

## 发布方案

首版保持四个已有目标，使用各平台原生 runner。先支持用户已有的 QEMU，无 QEMU 时明确列出可用功能。若产品要求离线开箱即用，再单独验证随包分发。

| 平台 | Tauri 建议产物 | 发布前必须验证的事项 |
| --- | --- | --- |
| Windows x64 | NSIS 安装 EXE，企业环境按需补 MSI | [WebView2 安装方式](https://v2.tauri.app/distribute/windows-installer/)及离线策略、[代码签名](https://v2.tauri.app/distribute/sign/windows/)、中文长路径、进程取消与文件锁。新签名也可能出现 SmartScreen 提示 |
| macOS ARM64 | .app + DMG | 官网分发使用 [Developer ID Application 签名和公证](https://v2.tauri.app/distribute/sign/macos/)，验证从 Finder 启动时发现 QEMU、下载后首次打开、外置盘授权。Intel 版按实际需求另测 |
| Linux x64 / ARM64 | 先为明确支持的 Debian/Ubuntu 系列发 .deb，再评估 AppImage | [WebKitGTK 4.1 与 glibc 基线](https://v2.tauri.app/distribute/debian/)按所支持的最旧系统选定，固定构建环境，避免直接继承 ubuntu-latest。ARM [AppImage](https://v2.tauri.app/distribute/appimage/) 在 ARM runner 上构建，验证 Wayland/X11 和文件选择器 |

若内置 QEMU，[Tauri sidecar](https://v2.tauri.app/develop/sidecar/) 需要按目标架构准备二进制，还要打包匹配的动态库和模块，检查签名、来源、更新机制及 [QEMU 和各组件的再分发许可](https://www.qemu.org/docs/master/about/license.html)。在完全没有系统 QEMU 的机器上验证。把这一部分与换框架分开估算。

保留现有版本去重、标签校验、草稿重试和全部产物齐备才公开的发布策略。迁移期间单独使用手动触发的原型构建，仅上传 CI artifacts。完成切换后从统一版本源生成应用版本和标签，更新产物清单，在上传前跑测试、安装启动检查、签名验证和 SHA-256 清单生成。正式包禁用调试接口。安装包签名和自动更新签名分开管理。

## 工作量与决策点

粗估按一名熟悉 Rust、前端和桌面 CI 的开发者，延续现有功能与四个目标、使用外部 QEMU、有可用测试机和证书。未计证书等待、应用商店、自动更新、内置 QEMU 或新增架构。以下为规划估计，非实测工期。

| 工作项 | 人日 |
| --- | ---: |
| 共用的真实 QEMU 回归样本与现有问题修复 | 3–5 |
| 保留 Avalonia 路线追加安装包、签名与四目标验证 | 4–8 |
| 选择重写路线追加 Rust 核心与 QEMU 集成 | 9–15 |
| 重写路线追加 Tauri UI、IPC 和配置迁移 | 5–8 |
| 重写路线追加四目标打包、签名与安装回归 | 6–10 |

两条路线含共用工作分别约 **7–13 人日**和 **23–38 人日**。若选择试验，先从重写预算中投入 **3–5 人日**，完成一个有界原型，覆盖 RAW → ESXi、QCOW2 → GPT 回读、进度与取消、四目标构建。保留现有版本作为对照。

**继续重写的条件**：原型能正确回读上述样本，无覆盖、无取消后残留，四目标能安装启动。对相同磁盘、同一 QEMU、同一输入分别测下载量、安装占用、冷启动、整组进程峰值内存、导入和转换耗时。如主要目标是减小体积，分别记录系统已有依赖和全离线安装两种成本。只有收益达到预先选定的产品目标或独立 Rust 库已有明确用途，才继续替换剩余功能。
