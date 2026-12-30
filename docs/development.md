# 开发指南

[项目首页](../README.md) · [使用指南](guide.md) · [协议与实测](protocol.md)

## 自动构建与打包

[Build OBudsMgr](../.github/workflows/build.yml) 在推送到 `main`、推送 `v*` 标签以及向 `main` 提交 PR 时运行。也可以在 **Actions → Build OBudsMgr → Run workflow** 手动构建。四个任务独立运行，成功的任务各上传一个 ZIP。全部成功后，工作流核对四份产物，为 GitHub Release 准备八个下载文件及 `SHA256SUMS`。只有推送版本标签时才会运行具有仓库内容写入权限的发布任务。

| 构建任务 | GitHub 运行器 | 可用文件 |
| --- | --- | --- |
| Windows x64 | `windows-2025` | x64 MSVC 便携版 `obudsmgr.exe` |
| Windows ARM64 | `windows-11-arm` | ARM64 MSVC 便携版 `obudsmgr.exe` |
| Linux x64 | `ubuntu-24.04` | x86_64 AppImage、amd64 DEB、x86_64 RPM |
| Linux ARM64 | `ubuntu-24.04-arm` | aarch64 AppImage、arm64 DEB、aarch64 RPM |

每个 Actions 构建 ZIP 均附带 `SHA256SUMS`、许可证和当前提交的源码归档。Linux 在解压目录运行 `sha256sum -c SHA256SUMS`，然后按发行版选择一种格式。直接从 [Releases](https://github.com/LuoYingPiaoXue/OBudsMgr/releases) 下载时，选择单个安装包即可。若同时下载了该版本的校验清单，可用 `sha256sum --check --ignore-missing SHA256SUMS` 校验当前目录已有的文件。

- Debian、Ubuntu 和 Armbian 使用 `sudo apt install ./obudsmgr_*.deb`。
- Fedora 使用 `sudo dnf install ./obudsmgr-*.rpm`。
- AppImage 可直接运行 `chmod +x OBudsMgr-*.AppImage` 和 `./OBudsMgr-*.AppImage`。如果系统没有 FUSE，可尝试 `./OBudsMgr-*.AppImage --appimage-extract-and-run`。AppImage 自带 OpenSSL 3，仍需主机的图形环境、字体、BlueZ 和系统 D-Bus。

### 发布与预演

在 [Actions → Build OBudsMgr](https://github.com/LuoYingPiaoXue/OBudsMgr/actions/workflows/build.yml) 点击 **Run workflow**，选择 `main` 并填写可选的 `preview_tag`，例如 `v0.1.0-beta.1`。预演会使用该版本编译、打包、校验并上传 `release-files` 供检查。手动运行不会创建标签或公开 Release。

| 标签示例 | GitHub 发布类型 |
| --- | --- |
| `v0.1.0-alpha.2` | Alpha 预发布 |
| `v0.1.0-beta.1` | Beta 预发布 |
| `v0.1.0-rc.1` | 候选预发布 |
| `v0.1.0` | 正式发布 |

标签以小写 `v` 开头，主版本、次版本和修订号之间用点分隔。预发布还要加小写的 `-alpha.N`、`-beta.N` 或 `-rc.N`。数字不带多余的前导零，其他格式不会发布。

发布前先提交代码并推送到 `main`。在仓库根目录检查工作区和最近一次提交，确保当前 `HEAD` 就是目标版本。标签只包含已经提交的内容。

```bash
git switch main
git pull --ff-only
git status --short
git log -1 --oneline
git tag -a v0.1.0-alpha.2 -m "OBudsMgr 0.1.0 Alpha 2"
git push origin refs/tags/v0.1.0-alpha.2
```

最后一条命令只推送这个标签。发布任务会再次核对远程标签指向的提交，创建带有下载表格和自动更新说明的草稿，上传两份 Windows ZIP、六份 Linux 安装包与校验清单。GitHub 返回的九个文件摘要全部匹配后才公开发布。

- **上传中断**时在原 Actions 运行页选择 **Re-run failed jobs**。同一次运行会续传自己的草稿，保留其他草稿和已公开的 Release。
- **已发布版本需要修复**时提交改动并递增版本号，例如从 `alpha.2` 升到 `alpha.3`。请勿移动已发布的标签。
- **复现标签构建**时，源码归档保留提交原貌。请在干净的源码副本里用 Python 3.11 或更高版本执行 `python3 .github/scripts/version.py v0.1.0-alpha.2`，再按下文构建。Windows 可用 `python`。脚本会在当前副本中同步 `Cargo.toml` 和 `Cargo.lock` 的工作区版本。CI 只修改临时副本，不回写仓库。普通分支构建继续使用提交里的版本号。

### 本地复现 Linux 打包

工作流在两个架构上均使用 Debian 12（`rust:1-bookworm`）原生编译。DEB 和 RPM 以 glibc 2.36 为基线。请在相同架构的 Debian 12 环境中安装下文的编译依赖，然后从仓库根目录执行以下命令。

```bash
sudo apt install binutils curl desktop-file-utils jq librsvg2-bin rpm squashfs-tools
cargo build --release --locked -p obudsmgr
bash packaging/linux/fetch-tools.sh
version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "obudsmgr").version')
bash packaging/linux/package.sh "$version" "$(dpkg --print-architecture)"
(cd dist && sha256sum -c SHA256SUMS)
```

打包工具来自 [nFPM](https://github.com/goreleaser/nfpm/releases/tag/v2.49.2) 和 [AppImage Type 2 runtime](https://github.com/AppImage/type2-runtime/releases/tag/20251108)。升级时同步更新 `fetch-tools.sh` 中的版本及两种架构的 SHA-256。工作流验证程序和安装包的架构、菜单入口、图标及可执行文件，并用运行时自身解包 AppImage。

## 使用 Windows MSVC 工具链

在 Windows x64 上安装支持 Rust 2024 edition 的稳定版 Rust、Visual Studio C++ 构建工具和 Windows SDK。以下命令均在包含 `Cargo.toml` 的仓库根目录执行，默认运行桌面应用。

```powershell
cargo run --locked
cargo test --workspace --locked
cargo build --release --locked
```

## 使用 Windows GNU 工具链

也可以通过 rustup 安装 GNU 工具链，使用仓库内的 `dev.ps1` 调用 LLVM。脚本只在执行期间调整当前进程的构建变量，不更改默认工具链。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup component add llvm-tools-preview clippy --toolchain stable-x86_64-pc-windows-gnu
```

在项目根目录运行下列命令。

```powershell
.\dev.ps1 run --locked
.\dev.ps1 test --workspace --locked
.\dev.ps1 clippy --workspace --all-targets --locked '--' -D warnings
.\dev.ps1 build --release --locked
```

两种方式生成的发布版程序都位于 `target\release\obudsmgr.exe`。调试版会保留终端。更新程序前请从托盘右键菜单退出正在运行的版本。

## Linux 与 BlueZ

Ubuntu、Debian、Armbian 的原生构建使用稳定版 Rust。以下是基于 Debian 12 的桌面构建示例。运行桌面版还需要 X11 或 Wayland 会话，中文界面建议安装中文字体。

X11 默认使用软件渲染。原生 Wayland 使用 EGL 和 OpenGL ES 绘制透明圆角。如果驱动无法初始化，可执行 `SLINT_BACKEND=winit-software ./obudsmgr`，此时 Wayland 下主窗口和快捷面板会改用直角，避免边缘出现黑块。

```bash
sudo apt install build-essential pkg-config libfontconfig-dev libssl-dev libxkbcommon0 libwayland-egl1 libegl1 libgles2 fonts-noto-cjk bluez
cargo build --locked --release -p obudsmgr
./target/release/obudsmgr
```

使用普通用户运行管理器。BlueZ 负责配对和音频。先在系统中连上耳机，退出其他管理器，再运行下面的诊断命令。第一条列出配对设备，第二条用实际地址替换示例地址。诊断程序只依赖核心库，可以在没有图形界面的板卡上单独构建。请勿在分享输出时泄露蓝牙地址或自定义名称。

```bash
cargo run --locked -p buds-session --example battery
OBUDSMGR_BLUEZ_DEBUG=1 cargo run --locked -p buds-session --example battery -- 01:23:45:67:89:AB
```

`OBUDSMGR_BLUEZ_DEBUG=1` 将管理服务的 UUID、连接阶段和 D-Bus 错误名输出到标准错误，方便区分主、备服务的结果。Linux 后端从系统总线的 `ObjectManager` 获取已配对设备，每次连接单独注册客户端 Profile 并调用 `ConnectProfile`。BlueZ 查询 SDP 信道后，通过 `NewConnection` 交付 RFCOMM 描述符。断开时只关闭本程序的字节流并注销 Profile，保留系统音频。

常规测试使用 Unix 套接字对。安装了 `dbus-daemon` 时还可单独运行端到端测试，它启动私有总线和模拟 BlueZ，覆盖设备枚举、备用 UUID、描述符传递、三路电量、充电标志和断开清理。

```bash
cargo test --locked -p buds-transport -p buds-session -p buds-protocol
cargo test --locked -p buds-session --test linux_bluez -- --ignored
```

## 代码结构

| 路径 | 职责 |
| --- | --- |
| `apps/desktop/ui` | Slint 窗口、托盘、设备选择、独立电量组件和 SVG 资源 |
| `apps/desktop/src` | Rust 界面绑定、产品图加载、事件分发、无窗口交互测试 |
| `apps/desktop/src/product_art/model` | GLB 场景解析、wgpu 离屏渲染和材质着色器 |
| `crates/protocol` | 纯 Rust 编解码、长度校验、粘包、半包、分片与电量解析 |
| `crates/session` | Tokio 会话、后台阻塞 I/O、命令和状态通道、超时、刷新 |
| `crates/transport` | 设备枚举与 RFCOMM 字节流，按目标平台选用实现 |

新增后端时，参考 `crates/transport/src/lib.rs` 中的 `Transport` 与 `Link`。Windows 使用 Winsock，Linux 使用 BlueZ，macOS 的 `macos.rs` 目前返回 `Unsupported`。连接要有超时，读取应定期返回超时，以便响应取消与后续查询。

侧栏导航位于 `apps/desktop/ui/sidebar.slint`，手势界面位于 `apps/desktop/ui/gestures.slint`。自绘窗口控件位于 `apps/desktop/ui/titlebar.slint`。后台自动连接的轮询、重试和手动断开逻辑见 [`presence.rs`](../crates/session/src/presence.rs)。

## 无界面诊断

以下命令默认只列出设备。第二条中的地址为示例，替换为第一条列出的目标地址可进行一次电量查询。不要同时打开两个客户端连接同一耳机。诊断输出包含设备名和地址，对外分享前请遮盖。

```powershell
.\dev.ps1 run -p buds-session --example battery
.\dev.ps1 run -p buds-session --example battery '--' '01:23:45:67:89:AB'
```

## 测试与界面快照

常规测试覆盖协议编解码、模拟耳机会话、Windows 本地回环、托盘和 Slint 交互。模拟会话不会连接真实耳机。自动连接测试覆盖同名设备、延迟上线、手动断开、意外掉线和取消正在进行的连接。登录启动项测试读写独立的临时注册表项。

导出界面快照时使用模拟设备，不需要公开真实蓝牙地址。PowerShell 示例会将图片输出到 `target\previews`。

```powershell
New-Item -ItemType Directory -Force -Path target\previews | Out-Null
$env:OBUDS_PREVIEWS = (Resolve-Path target\previews).Path
.\dev.ps1 test --locked -p obudsmgr desktop_flow_and_snapshots
```

可用 `OBUDS_MODEL_FRAME` 指定已有的模型渲染 PNG 作为界面测试输入。并行运行模型和界面测试时，请给输入文件使用独立路径，以免与模型测试输出重名。

## 在线资源和图形测试

默认跳过四项需要联网或图形设备的测试。`official_catalogue` 校验 OPPO 公开目录。以下命令会一并运行这些测试，可用于发布前核对。

```powershell
.\dev.ps1 test --workspace --locked '--' --include-ignored
```

开发时可运行 `.\dev.ps1 test --locked heymelody_variants '--' --ignored` 单独检查上述五组资源和离线缓存。该测试会访问公开索引及图片服务器，不连接蓝牙。协议参考 [QuickBuds](https://github.com/spizganed/QuickBuds/blob/4c593a31a89005b0e9c334776f374cc2390a06bc/docs/OPPO-PROTOCOL.md#L484)，资源配置参考 [HeyMelody Windows 研究记录](https://github.com/swift-lee/heymelody-windows/blob/47e62740e90a070c19268d3325c5460e1606ec13/docs/research/cloud-device-artwork.md#L34-L62)。

开发时可用 `.\dev.ps1 test --locked heymelody_models '--' --ignored` 检查四款模型的下载和离线缓存。运行 `.\dev.ps1 test --locked rotate_official_models '--' --ignored` 还会使用本机图形设备渲染正面、侧面、背面和底部，检查裁切和复位。模型格式参考 [Free4 丹拿版资源记录](https://github.com/swift-lee/heymelody-windows/blob/47e62740e90a070c19268d3325c5460e1606ec13/docs/research/enco-free4-dynaudio-model.md)。

## 型号识别与资源来源

连接后，管理器复用型号查询的应答（`0x8103`），再发送一次只读的色号查询（`0x010B`）。色号 `0` 有效，未应答时保留未知状态。图片匹配独立于音效和降噪的写入权限。改过蓝牙名称的设备也可以用硬件型号和配色匹配。

- 先用型号 ID 和色号向第三方公开索引 [EncoAPI](https://encoapi.tianli0.top/) 查询资源包地址和 SHA-256。随后从欢律使用的 HeyTap 图片服务器 `iot-earbuds-cn.heytapimage.com` 下载对应的 control 包。管理器校验型号、色号、地址和摘要，在内存中只读取配置及必要的位图。程序不内置、仓库不捆绑机型资源包。
- 双耳都在盒内时显示整机图。离盒后优先显示左右耳分图。部分老款没有分图，始终显示整机图。已在线验证 [Free4 丹拿版](https://encoapi.tianli0.top/v1/models/06C010/resources?color=3)、普通版的[水漾蓝](https://encoapi.tianli0.top/v1/models/068C10/resources?color=1)和[珠光白](https://encoapi.tianli0.top/v1/models/068C10/resources?color=4)、[初代 Enco Free](https://encoapi.tianli0.top/v1/models/060410/resources?color=0) 和 [W31](https://encoapi.tianli0.top/v1/models/060810/resources?color=0) 的图片下载与解析。实机测试限于 Free4 丹拿版，`06C010` 和色号 `3`。
- 尚未连接或没有读到配色时，可按本机名称在 [OPPO 智能声学目录](https://www.oppo.com/cn/headphones/) 中查找参考图。已知配色但欢律资源不可用时，仅在已核对对应款式的 Free4 上使用[商城图片](https://www.opposhop.cn/cn/web/products/33453.html)。没有匹配项时显示通用图标。点击「刷新状态」可重试加载，重新连接可重读色号。
- 索引服务可以看到所查询的型号和色号，网络请求不附带蓝牙名称、地址、序列号或账户信息。Windows 缓存位于 `%LOCALAPPDATA%\OBudsMgr\art-v1`。索引缓存 7 天，商城和官网页面缓存 24 小时，刷新失败时可使用上次的有效缓存。资源包按地址复用，仍须通过 SHA-256 校验。

模型和 2D 图片使用同一份型号、色号索引。后台从 `iot-heythings-cn.heytapimage.com` 下载并校验 model 包，从配置指定的 VFXMS 容器读取嵌入的 GLB，在本机使用 wgpu 渲染网格和材质。光照由桌面端计算，可能和手机端略有差异。模型缓存和图片保存在同一目录，发布包不内置各机型素材。Free4 丹拿版首次下载模型约 8.8 MB。

已经验证 Free4 丹拿版、普通版的水漾蓝与珠光白、初代 Enco X 黑色的模型下载和渲染，其中丹拿版已连接实机。当前支持单材质、内嵌贴图的静态 GLB。仅有 WebP、资源缺失、下载失败或图形设备不可用时继续显示 2D，点击「刷新状态」可重试。模型仅用于展示，旋转和切换视图均不会向耳机发送命令。

## 界面与参考资料

界面由 [Slint](https://slint.dev/) 构建，「关于」页包含内置的 AboutSlint 组件。OBudsMgr 采用 [GPL-3.0-only](../LICENSE)，具体授权范围见[项目首页](../README.md#许可证)。通信资料、支持范围和实机回包见[协议与实测](protocol.md)。
