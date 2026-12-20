# Desktop Organizer

原生 Win32 桌面图标整理工具：把指定显示器上的桌面图标按自定义区域自动归类、定位和恢复。  
Native Win32 desktop icon organizer for Windows: lightweight, multi-monitor aware, and local-first.

![promo video](desktop-organizer-promo.mp4)

> 宣传演示视频中的图标、文件名与整理结果均为示例数据，不包含真实桌面内容。

## 特性

- **原生轻量**：纯 Win32 GDI 绘制，无 Electron / WebView / GPU 依赖，常驻内存小
- **多屏独立布局**：按显示器硬件 ID 保存布局，重启或接入顺序变化后仍能恢复；记住上次查看/整理的屏幕
- **自定义区域**：拖拽创建区域、移动/缩放、80px 吸附网格、越过屏幕自动贴边、不同分辨率布局自动适配
- **图标预览**：左侧画布与右侧预览实时显示每个区域将收纳的图标，未分类快捷方式自动兜底
- **排列形状**：支持矩形、爱心、圆形、星形、螺旋、文字等多种图标排列方式
- **一键整理**：将图标移动至对应区域；支持撤销 / 重做、区域配置导入 / 导出
- **桌面监听与自动化**：`ReadDirectoryChangesW` 监听新增图标自动整理；开机自启动、登录后恢复布局、关闭到托盘
- **多语言**：简体中文、English、日本語、한국어、हिन्दी
- **隐私友好**：配置保存在本机 `%APPDATA%\DesktopOrganizer\config.json`，无联网、无遥测

## 技术栈

| 组件 | 实现 |
|---|---|
| 语言 | Rust |
| 界面 | 原生 Win32 GDI 自绘（无 eframe / egui） |
| 系统接口 | `windows` crate 0.58 |
| 桌面控制 | Win32 Shell ListView API |
| 文件监听 | `ReadDirectoryChangesW` 独立线程 |
| 单实例 / 托盘 | `CreateMutexW` / `Shell_NotifyIconW` |
| 辅助进程 | 文件对话框、缩略图提取隔离子进程，避免主进程内存膨胀 |

## 构建

要求：Windows 10/11、Rust 工具链。

```powershell
cargo build --release
```

产物：`target\release\desktop-organizer.exe`

## 使用

1. 运行 `desktop-organizer.exe`，首次启动自动按当前屏幕生成默认区域布局。
2. 在顶部选择显示器，拖拽区域移动/缩放，右侧“布局”页可编辑区域名称、文件类型、间距、排列形状等属性。
3. 在“预览”页确认每个区域将收纳的图标；未被其他区域匹配的图标由“程序(未分类)”兜底。
4. 点击右上角“整理”执行整理；“撤销 / 重做”可回退操作。
5. 关闭窗口默认最小化到托盘；右键托盘可打开、立即整理、恢复布局、退出。
6. “设置”页可开关开机自启动、自动恢复、桌面新增图标自动整理、关闭到托盘，以及导入/导出区域配置。

配置文件：`%APPDATA%\DesktopOrganizer\config.json`

## 目录结构

```text
src/
  main.rs       窗口、托盘、消息循环、快捷键与辅助进程入口
  app.rs        状态、配置同步、整理/撤销、预览数据
  ui.rs         Win32 GDI 界面绘制、命中测试与鼠标键盘交互
  desktop.rs    桌面 ListView 定位、图标枚举与整理
  config.rs     配置 v4、多屏 profile、默认布局与分辨率适配
  monitor.rs    显示器枚举（硬件 ID）
  icons.rs      图标提取与 DIB 缓存
  thumbs.rs     缩略图批量提取辅助进程
  shapes.rs     图标排列形状引擎
  watcher.rs    桌面文件监听
  filedlg.rs    原生文件对话框辅助进程
  shortcut.rs   快捷方式解析
  autostart.rs  开机自启动
  i18n.rs       多语言文案
```

## 许可

[MIT](LICENSE)
