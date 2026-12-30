# DeskCapsule Windows 异常退出守护

从项目根目录安装或更新当前用户的守护任务。需要 Windows 自带的 64 位 .NET Framework 编译器和任务计划程序。

```powershell
.\tools\watchdog\install.ps1 -Exe .\release-dist\0.2.2-probe\DeskCapsule.exe
python .\tools\watchdog\test_watchdog.py
```

安装脚本会将 DeskCapsule.Watchdog.exe 放在主程序旁边，并立即启动登录任务。主程序的开机启动设置保持独立。更换发布目录时，对新路径重新运行安装脚本。测试使用临时目录和模拟程序。

守护只接管当前 Windows 会话中与安装路径匹配且已写入 session.lock 的进程。进程退出 1.8 秒后，若原会话标记还在且系统没有关机，则尝试启动同目录主程序。5 分钟内最多尝试 3 次，达到上限后等待手动启动。正常退出请使用托盘菜单。任务管理器强制结束会触发恢复。带有 health 模块的主程序每 5 秒检查窗口、显示区域和前端心跳。连续异常 4 次会重挂窗口、重建显示区域并刷新 WebView，8 次时重载页面，16 次时才尝试退出并由守护重新启动。退出前检查本次会话标记、守护接管状态和文件操作。重载及重启可能丢失尚未保存的编辑。

输入桌面不可访问、全屏遮挡、长时间采样中断、配置保护、文件处理或退出时会重置异常计数。正常空布局和堆叠不触发重启。守护需要先观察到原生心跳。首次心跳前的启动卡死、文件操作期间冻结，以及外部守护也被冻结的情况不强制重启。

日志位于 %APPDATA%\com.deskcapsule.desktop\watchdog.log。若需卸载，建议先从托盘正常退出主程序，再执行以下命令。

```powershell
$name = 'DeskCapsule-Watchdog-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
Stop-ScheduledTask -TaskName $name
Unregister-ScheduledTask -TaskName $name -Confirm:$false
```


## 进程冻结和画面停滞

外部守护每秒检查原生心跳。心跳中断后通过有超时的 WM_NULL 消息确认窗口是否响应。两个信号持续异常约 45 秒，且会话、进程路径、重启额度和操作状态仍符合要求时，才终止卡死的进程并按异常退出流程重启。

前端每 4 秒切换一次胶囊边缘 2 × 2 CSS 像素的灰色标记。守护只在标记位置归属主窗口时读取单个像素，最多探测 8 个胶囊，不存储图像或颜色日志。完成明暗校准后，连续 5 次采样静止且没有其他已校准的胶囊显示正常变化，才向主程序报告异常。主程序沿用 20、40、80 秒的分级恢复。遮挡后重新计数。未校准、全部遮挡、局部渲染异常但标记仍变化时，不能据此判定画面冻结。

在交互式 Windows 桌面运行 python tools/watchdog/test_freeze.py 可进行隔离测试。测试启动临时的 12 × 12 窗口，模拟画面静止但心跳继续，再暂停临时进程的全部线程，验证新进程启动及重新校准。测试不修改真实布局，不触发显卡驱动故障。
