# ScreenControl · 屏幕控制

一个轻量的 Windows 托盘小工具：**一键关闭 / 点亮屏幕，支持多屏任意组合，内屏作基准常亮**。

原生 Win32（Rust + windows-rs）实现，无 Electron / 无 WebView2 / 无 .NET 运行时依赖。
单文件约 **350 KB**，运行内存约 **12 MB**。

---

## 功能

- **逐屏开关**：勾选任意几块显示器「息屏 / 开启」，其余屏幕不受影响
- **内屏基准**：笔记本内置屏固定为基准，不参与摘除，避免把自己锁在黑屏外
- **全熄屏 / 全开启**：一键操作（全熄屏在 Modern Standby 机器上等同于睡眠，见下文说明）
- **保留布局**：逐屏开关后自动恢复原有的排列、分辨率与旋转方向（竖屏不会变横屏）
- **昵称**：给每块屏起名字（如「左便携」「主显示器」），持久保存
- **托盘弹窗**：左键托盘弹出，点界面外任意位置或再点托盘收起
- **右键菜单**：显示界面 / 退出
- **全局热键**：`Ctrl + Alt + Shift + M` 全熄屏 / 点亮
- **深色 / 浅色主题**：跟随系统主题自动切换（含托盘图标）
- **任意数量显示器**：窗口高度随屏幕数量自适应，超过屏幕高度时可鼠标滚轮滚动
- **任意连接方式**：HDMI / DisplayPort / USB-C / DisplayLink / 虚拟显示器 / Miracast（只要 Windows 能枚举到）

## 界面

深色主题：

![深色主题](docs/mockups/dark.png)

浅色主题：

![浅色主题](docs/mockups/light.png)

## 工作原理

Windows 提供两套独立的显示控制机制，本项目组合使用：

| 层级 | API | 作用 |
|---|---|---|
| **拓扑层** | `QueryDisplayConfig` / `SetDisplayConfig`（CCD） | 启用或摘除指定显示器的显示路径。屏幕失去信号进入待机（不发光），Windows 会实时识别屏幕增减并自适应重排桌面 |
| **电源层** | `WM_SYSCOMMAND` + `SC_MONITORPOWER` | 关闭 / 点亮当前所有已启用屏幕的背光，不改变拓扑 |

要点：

- **逐屏开关**走拓扑层：摘除某块屏的路径，其余屏保持原样，Windows 自动把窗口迁到剩余屏幕
- **全熄屏**走电源层：拓扑不变、窗口不乱跑
- **布局保持**：以「完整拓扑主快照」为基准，开关某屏时只改该路径的 `DISPLAYCONFIG_PATH_ACTIVE` 标志，其余属性（旋转、分辨率、位置、源）原封不动
- **身份识别**：使用 CCD 设备实例段（`DISPLAY#<ID>#<Instance>#<GUID>` 的第 3 段）作为稳定键，避开会变化的 GDI 名与显示器 ID 段；无设备路径的设备回退到 `adapter LUID + target ID`

## 系统要求

- Windows 10 / 11（x64）
- **管理员权限**：修改显示拓扑需要管理员。程序使用 `requireAdministrator` 清单，启动时 UAC 确认一次
- 无需安装 .NET、WebView2 或任何运行时

> 为什么需要管理员？
> 在部分机器上（包括开发测试机），非管理员进程调用 `SetDisplayConfig` 会返回 `ERROR_ACCESS_DENIED(5)`，即使 `SDC_VALIDATE` 也被拒绝。为保证逐屏开关稳定可用，程序整体以管理员运行。

## 构建

### 依赖

- Rust stable（MSVC 工具链）
- Visual Studio Build Tools（MSVC 链接器）
- Windows SDK（`mt.exe`，用于嵌入提权清单）

### 构建步骤

```powershell
# 1. 编译
cargo build --release

# 2. 嵌入提权 + DPI 清单（必需）
& "$env:ProgramFiles(x86)\Windows Kits\10\bin\<SDK版本>\x64\mt.exe" `
    -nologo -manifest crates/win32-app/app.manifest `
    -outputresource:target/release/screen-control-win32.exe;1
```

或直接运行：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/build.ps1
```

产物：`dist/ScreenControl.exe`

### 开发调试

```powershell
cargo run -p screen-control-win32
```

调试版没有提权清单，逐屏开关会失败（需要管理员），仅用于界面调试。

## 使用

1. 运行 `ScreenControl.exe`，UAC 确认
2. 启动后只有托盘图标（静默启动）
3. 左键点击托盘图标 → 弹出控制面板
4. 首次使用建议先点 **保存布局**，记录当前排列为基准
5. 点某块屏右侧开关即可息屏 / 开启；点屏名字可改昵称
6. 点界面外任意位置收起


## 安装版 / 绿色版

- **绿色版**：直接运行 `ScreenControl.exe`（单文件，无需安装）
- **安装版**：解压后右键 `install.bat` 以管理员身份运行；会安装到 `%LOCALAPPDATA%\Programs\ScreenControl`、创建开始菜单快捷方式，并注册「最高权限 + 登录触发」的开机自启计划任务；卸载运行 `uninstall.ps1`
- 打包脚本见 `packaging/`，发布包由 `scripts/build.ps1` 构建后压缩生成
## 配置文件

存放在 `%APPDATA%\ScreenControl\`：

| 文件 | 说明 |
|---|---|
| `master.bin` | 完整拓扑主快照（布局、分辨率、旋转、源） |
| `nicknames.json` | 屏幕昵称 |

删除该目录即可恢复默认。

## 项目结构

```
screen-control/
├── Cargo.toml                 # workspace
├── crates/
│   ├── display-core/          # 显示控制核心库
│   │   └── src/
│   │       ├── lib.rs         # 枚举、DPMS、保活、DPI、任务栏、单实例
│   │       ├── screen.rs      # 屏幕模型与身份键
│   │       ├── topology.rs    # CCD 拓扑查询/应用
│   │       ├── control.rs     # 主快照、逐屏开关、全开
│   │       ├── layout.rs      # 布局快照与恢复
│   │       └── power.rs       # 电源请求（探索代码，当前未启用）
│   └── win32-app/             # Win32 图形界面与托盘
│       ├── src/main.rs
│       ├── app.manifest       # requireAdministrator + PerMonitorV2
│       ├── app.rc             # 图标资源
│       └── assets/            # 应用 / 托盘图标
├── docs/                      # 开发文档与截图
├── scripts/build.ps1
└── README.md
```

## 已知限制

1. **全熄屏 = 睡眠**（部分机器）：在「连接待机（Modern Standby S0）」的机器上，`SC_MONITORPOWER` 会直接触发系统进入待机，此时主机不能继续挂机。这是 Windows 电源模型的行为，无法通过应用层规避；传统 S3 机器上则是纯熄屏。
2. **换接口 / 换 USB 口**：显示器设备实例段会变化，会被视为新屏幕，昵称与布局需重新设置。除非显示器提供唯一 EDID 序列号，否则无法跨端口保持身份。
3. **克隆 / 镜像模式**：两块物理屏共用同一个显示源，属于同一画面；逐屏关闭其中一条路径可能影响共用源的另一块。
4. **DisplayPort 深度休眠**：显示器彻底断电后会从系统枚举中消失，任何软件都无法控制不存在的设备。
5. **驱动不暴露 CCD target 的虚拟显示器**：无法通过 `SetDisplayConfig` 控制，需厂商 SDK。

## 开发文档

- [电源管理分析](docs/电源管理分析.md)
- [代码审查：显示器识别](docs/代码审查-显示器识别.md)

## License

[MIT](LICENSE)

---

## English

**ScreenControl** is a tiny Windows tray utility to turn individual monitors on/off or all at once. Built with Rust and raw Win32 APIs (no Electron, no WebView2, ~350 KB binary, ~12 MB RAM).

- Per-monitor enable/disable via the Windows CCD API (`SetDisplayConfig`)
- Preserves arrangement, resolution and rotation
- Tray popup UI, global hotkey, light/dark theme
- Requires administrator privileges (Windows restriction on display topology changes)

Build with `cargo build --release` then embed `crates/win32-app/app.manifest` using `mt.exe` (see above). MIT licensed.



