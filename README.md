# DeskCapsule — Windows 10/11 桌面半透明收纳文件夹插件

基于 **Tauri v2 (Rust + Win32 Shell API)** 与 **React + TypeScript** 构建的 Windows 桌面图标收纳插件。

## 已锁定的出厂基准参数

```css
slot-cell: 104px × 108px (exclusive 1×1);
background: rgba(250, 253, 255, 0.16); /* 暗色壁纸自适应为 rgba(24, 32, 48, 0.16) */
backdrop-filter: blur(48px) saturate(175%);
border-radius: 38px; /* 展开面板 38px；收起态 60×60 胶囊 24px */
transition: spring(stiffness: 520, damping: 29);
```

## 核心特性

1. **1×1 单格独占网格引擎 (`src/engine/gridEngine.ts`)**：胶囊与普通桌面图标严格平权占用 `104×108px` 单格槽位，拖拽互换槽位 / 拖入收纳 / 最近空闲格回落。
2. **同体四象限原地延伸与多胶囊并发池 (`src/App.tsx`, `src/engine/quadrantAnchor.ts`, `src/engine/springMath.ts`)**：无双窗口分裂；支持多胶囊快速点击时的“一收一放”并发衔接与盒内 FLIP 图标轨迹插值；盒外其余图标保持原位静止于毛玻璃正后方。
3. **五层 Z 轴防穿透与 120ms 防连点锁**：`z-index` 严格分层（`33 > 30 > 29 > 28 > 11`），并在收起动画及停稳后 `120ms` 锁定底层图标点击。
4. **Windows 系统底层集成 (`src-tauri/src/win32/`)**：
   - `desktop_layer.rs` 只使用 Progman 和 WorkerW 判断桌面层级。主窗口独立于 Explorer，保持在普通应用、任务栏和交互浮窗下方。
   - `desktop_scanner.rs` & `icon_extract.rs`: 扫描用户/公共桌面及系统图标，`IShellItemImageFactory` 提取 `256×256` 透明 PNG 缓存；
   - `context_menu.rs`: 系统原生 `IContextMenu` 右键菜单；
   - `native_icons.rs` & `hit_region.rs`: 原生 `SysListView32` 安全显隐守护及混排模式 `SetWindowRgn` 命中裁剪；
   - `occlusion.rs`: 前台全屏遮挡检测与 WebView2 `MemoryUsageTargetLevel` / `TrySuspend` 自动休眠。

## 本地运行与打包命令

> 构建 Windows 桌面版需预先安装 **Rust (`rustup`)**、**MSVC C++ Build Tools (Visual Studio 2022)** 与 **WebView2 Runtime**。

```bash
# 1. 安装前端依赖
npm install

# 2. 运行前端单元测试与生产构建校验
npm test
npm run build

# 3. 检查 Rust 后端编译（需已安装 Rust 与 MSVC）
cargo check --manifest-path src-tauri/Cargo.toml

# 4. 启动桌面开发调试模式
npm run tauri dev

# 5. 构建 Windows 安装包 (.msi / .exe)
npm run tauri build
```

## 桌面点击回归测试

0.2.3 将指针按下、拖动和松开视为同一次操作。捕获丢失、锁屏、挂起或再次按下时取消未完成的拖动。收起动画连续 1.2 秒没有推进时会清除残留面板。混排模式下应用处于活动状态时，原生层还会定期比对实际窗口区域，修复意外覆盖普通桌面图标的情况。

在 Windows 上安装 Python Playwright 和 Edge 后，可用下面的 PowerShell 命令测试。页面测试会拦截网络请求并模拟 Tauri 接口，使用独立的模拟布局。默认的 Rust 测试会跳过两个需要真实桌面的用例。

```powershell
npm.cmd test
npm.cmd run build
cargo test --locked --manifest-path src-tauri/Cargo.toml
$env:DC_UI_CYCLES = "30"
python.exe -B -u tests/desktop_smoke.py
```

实机复核应覆盖 Win+D、锁屏解锁、休眠唤醒、拖动中切换窗口。检查胶囊、普通图标、任务栏和其他应用能否交替连续点击，并确保取消拖动不会移动文件。隔离页面测试无法验证这些跨进程行为。
