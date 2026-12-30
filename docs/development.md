# 开发指南

[项目首页](../README.md) · [使用指南](guide.md) · [协议与实测](protocol.md)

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

## 代码结构

| 路径 | 职责 |
| --- | --- |
| `apps/desktop/ui` | Slint 窗口、托盘、设备选择、独立电量组件和 SVG 资源 |
| `apps/desktop/src` | Rust 界面绑定、产品图加载、事件分发、无窗口交互测试 |
| `apps/desktop/src/product_art/model` | GLB 场景解析、wgpu 离屏渲染和材质着色器 |
| `crates/protocol` | 纯 Rust 编解码、长度校验、粘包、半包、分片与电量解析 |
| `crates/session` | Tokio 会话、后台阻塞 I/O、命令和状态通道、超时、刷新 |
| `crates/transport` | 设备枚举与 RFCOMM 字节流，按目标平台选用实现 |

新增后端时，参考 `crates/transport/src/lib.rs` 中的 `Transport` 与 `Link`。在 `macos.rs` 或 `linux.rs` 实现配对设备枚举与按 UUID 打开字节流，分别可用 IOBluetooth、BlueZ。连接要有超时，读取应定期返回超时，以便响应取消与后续查询。预留模块当前明确返回 `Unsupported`。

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
