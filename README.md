<p align="center">
  <img src="apps/desktop/ui/art/icon.svg" width="76" height="76" alt="">
</p>

<h1 align="center">OBudsMgr</h1>

<p align="center">
  在 Windows 托盘查看 OPPO 耳机电量，切换降噪和音效。Linux 版已开放电量测试。<br>
  用 Rust、Slint 和 Tokio 开发的第三方桌面管理器。
</p>

<p align="center">
  <a href="https://github.com/LuoYingPiaoXue/OBudsMgr/releases">下载</a> ·
  <a href="#机型支持">机型支持</a> ·
  <a href="#从源码构建">从源码构建</a> ·
  <a href="docs/guide.md">使用指南</a> ·
  <a href="docs/development.md">开发指南</a> ·
  <a href="docs/protocol.md">协议与实测</a> ·
  <a href="#许可证">GPL-3.0-only</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
    <img src="docs/screenshots/overview-light.png" alt="OBudsMgr 设备概览，展示 Free4 丹拿版的 3D 模型、双耳和充电盒电量、降噪及调音预设" width="960">
  </picture>
</p>

## 下载与安装

在 [GitHub Releases](https://github.com/LuoYingPiaoXue/OBudsMgr/releases) 选择版本，按系统和架构下载一个文件。带 **Pre-release** 标记的版本供测试使用。每个版本附有 `SHA256SUMS` 校验清单。

| 系统 | x64 | ARM64 |
| --- | --- | --- |
| Windows | `windows-x64.zip` | `windows-arm64.zip` |
| Ubuntu、Debian、Armbian | `amd64.deb` | `arm64.deb` |
| Fedora 等 RPM 发行版 | `x86_64.rpm` | `aarch64.rpm` |
| Linux 便携版 | `x86_64.AppImage` | `aarch64.AppImage` |

Windows 解压后运行 `obudsmgr.exe`。Linux 上用 `uname -m` 确认架构，输出 `x86_64` 时选 x64，输出 `aarch64` 时选 ARM64。使用 AppImage 前请赋予执行权限。详见[安装说明](docs/development.md#自动构建与打包)。

想试用尚未发布的改动，可登录 GitHub，从 [Actions](https://github.com/LuoYingPiaoXue/OBudsMgr/actions/workflows/build.yml) 的 **Artifacts** 下载构建产物。

### 发布新版本

维护者在准备发布的提交上打标签并推送即可。以下命令以第二个 Alpha 版为例，推送标签会触发公开发布。

```bash
git tag -a v0.1.0-alpha.2 -m "OBudsMgr 0.1.0 Alpha 2"
git push origin refs/tags/v0.1.0-alpha.2
```

四个构建任务和校验全部通过后，`v0.1.0-alpha.2`、`v0.1.0-beta.1` 和 `v0.1.0-rc.1` 会自动标记为 **Pre-release**，`v0.1.0` 会正式发布。版本号由标签决定，详见[发布与预演](docs/development.md#发布与预演)。

## 连接第一副耳机

1. 在系统蓝牙设置里完成配对，确认耳机已连上这台电脑。
2. 打开下载或[自行编译](#从源码构建)的 OBudsMgr，点击 **连接耳机**。如果改过耳机名称，可从 **设备列表 → 显示全部设备** 中选择。
3. 看到左右耳电量后，打开 **设置 → 启动与连接**，按需开启自动连接。Windows 支持开机自启，托盘可用时还可开启隐藏主窗口。这三项默认关闭。

**开机时耳机可以留在盒里。** 启用自动连接后，管理器会在后台等待上次成功连接的耳机，每隔约 5 秒检查一次系统蓝牙状态。等你开盖、系统连上耳机，管理器就会自动接入。手动断开后，它会等耳机离线再上线，避免立即连回。

## 在桌面上能做什么

<img align="right" src="docs/screenshots/tray-light.png" width="262" alt="托盘快捷面板">

- **看电量**　分别查看左右耳和充电盒的电量、充电状态，以及入耳、入盒和盒盖状态。托盘图标可显示数字、电池或双耳电量。
- **调节聆听模式**　在降噪、自适应、通透和关闭之间切换。再次点击降噪，展开轻度、中度、深度和智能四档。
- **切换调音预设**　按实际型号和固件显示可用选项，普通版不会出现丹拿预设。
- **自定义手势和耳机设置**　分别编辑左右耳的日常及通话手势，管理设备双连、游戏模式、智能播放暂停和提示音音量。
- **查看耳机模型**　按型号与配色加载图片或 3D 模型。拖动旋转，双击复位。没有模型时保留 2D 视图。

单击托盘图标打开快捷面板，双击恢复主窗口，右键可彻底退出。默认关闭主窗口会保留后台连接。

<br clear="right">

> [!WARNING]
> **查找耳机会让双耳同时持续响铃。** 请先确认无人佩戴，并让两只耳机远离所有人的耳朵。找到后点击 **停止响铃** 或按 Esc。蓝牙断开时停止指令可能无法送达，请确认声音停止后再佩戴。[查看查找步骤](docs/guide.md#查找耳机)

## 机型支持

**Linux ARM64** 已在运行 Ubuntu 26.04 LTS 的 `gaokun3` 上完成首次实机验证。通过 BlueZ 连接 Enco Free4 丹拿版后，管理器能读取左右耳和充电盒电量。[查看实测记录](docs/protocol.md#linux-arm64-实测)。macOS 暂未实现蓝牙后端。

| 耳机 | 可用功能 | 验证情况 |
| --- | --- | --- |
| Enco Free4 丹拿版 `06C010` | 电量与佩戴、降噪、音效、手势、查找和更多设置 | Windows 实测固件 `138.138.105`。Linux ARM64 已实测连接和电量读取。各项实测范围见[协议记录](docs/protocol.md) |
| Enco Free4 普通版 `068C10` | 基础读数、普通版音效、手势、查找和更多设置。未开放降噪读写 | 模拟会话验证，尚未实机确认 |
| 其他型号 | 可以尝试读取电量、充电和佩戴状态，取决于耳机上报 | 兼容性未知 |

管理器按耳机上报的产品 ID 开放控制功能。能识别名称或加载模型，不代表该型号支持所有设置。界面截图使用模拟设备和示例读数。

<details>
<summary>查看更多界面 · 降噪、触控手势、更多设置、启动与连接</summary>

| 降噪控制 | 触控手势 |
| --- | --- |
| ![降噪档位内联展开](docs/screenshots/noise.png) | ![编辑左耳双击手势](docs/screenshots/gestures.png) |
| **更多设置** | **启动与连接** |
| ![双连、固件和提示音](docs/screenshots/more.png) | ![开机自启、隐藏窗口和自动连接](docs/screenshots/startup.png) |

</details>

## 从源码构建

在 Windows x64 上安装 Git 和稳定版 Rust。如果使用 MSVC 工具链，还需安装 Visual Studio C++ 构建工具和 Windows SDK。在 PowerShell 中运行以下命令。

```powershell
git clone https://github.com/LuoYingPiaoXue/OBudsMgr.git
cd OBudsMgr
cargo build --release --locked
.\target\release\obudsmgr.exe
```

没有配置 MSVC 时，可按[开发指南](docs/development.md#使用-windows-gnu-工具链)使用仓库内的 `dev.ps1` 和 Windows GNU 工具链构建。使用开机自启前，建议先把程序放在固定位置。

### Linux 测试版

在 Ubuntu、Debian 或 Armbian 上先用系统蓝牙设置配对并连上耳机。需要支持经典蓝牙和 RFCOMM 的适配器与内核，以及运行中的 BlueZ。安装稳定版 Rust 和[构建依赖](docs/development.md#linux-与-bluez)后，可在仓库根目录运行以下命令。

```bash
cargo build --release --locked
./target/release/obudsmgr
```

从 **设备列表** 选择耳机，检查左右耳与充电盒的电量。盒子未上报时会显示未知。无桌面的开发板可单独使用[电量诊断工具](docs/development.md#linux-与-bluez)。首次测试请只运行一个管理器实例。没有可用托盘宿主时，关闭主窗口会退出程序。

## 数据与反馈

- 蓝牙控制在本机完成。偏好和最近一副成功连接的耳机名称、蓝牙地址在 Windows 上保存在 `%APPDATA%\OBudsMgr\preferences.json`，在 Linux 上默认保存在 `~/.config/OBudsMgr/preferences.json`，支持 `XDG_CONFIG_HOME`。
- 图片和模型按需从网络加载。[EncoAPI](https://encoapi.tianli0.top/) 索引会收到型号和色号。资源请求不附带蓝牙名称、地址或序列号。详见[资源来源与缓存](docs/development.md#型号识别与资源来源)。
- 遇到问题可以[提交 Issue](https://github.com/LuoYingPiaoXue/OBudsMgr/issues)，附上耳机型号、固件版本、Windows 版本和复现步骤。截图或日志中请遮盖蓝牙地址、设备名称等个人信息。

## 许可证

OBudsMgr 的原创代码、文档和界面资源采用 [GNU 通用公共许可证第 3 版](LICENSE)（`GPL-3.0-only`），仅适用第 3 版。

分发本程序或修改版时，请保留相关版权声明并附上许可证全文。分发可执行文件时，还需按许可证第 6 条向接收者提供获取完整对应源码的方式。

第三方依赖遵循各自的许可证。运行时下载的耳机图片、3D 模型以及截图中展示的第三方素材和商标归各自权利人所有，不在本项目的授权范围内。

## 声明与致谢

OBudsMgr 是独立开发的非官方项目，与 OPPO、欢律及丹拿无隶属关系。感谢 [QuickBuds](https://github.com/spizganed/QuickBuds)、[EncoFree4-Control](https://github.com/uninner/EncoFree4-Control) 等项目公开的[协议资料与实测记录](docs/protocol.md#参考资料)。
