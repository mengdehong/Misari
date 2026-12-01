# wallpaperd

适用于 niri / Wayland 的动态壁纸服务。一条命令即可把图片、视频、GIF、GLSL shader 或 Wallpaper Engine（WE）壁纸设为桌面背景。

## 特点

- **全类型壁纸**：图片、视频、GIF、Shadertoy 风格 GLSL shader，以及 Wallpaper Engine 的 video / scene / web 三种项目。
- **多显示器友好**：每块屏幕独立运行、独立设置壁纸；也可以一条命令作用于全部屏幕。
- **切换平滑稳定**：支持 `fade`、`disc`、`honeycomb`、`spiral`、`stripes` 等转场动画；新壁纸加载失败时保留旧画面，不会黑屏。
- **省电省资源**：锁屏、休眠、当前工作区有全屏窗口时自动暂停；别的程序在发声时自动静音壁纸。
- **壁纸切换**：可在资源库、收藏或自建播放列表中按顺序/随机切换，并独立开启定时轮换。
- **素材库**：自动扫描壁纸目录和 Steam Workshop，支持收藏、播放列表、缩略图。
- **WE 壁纸可调**：可实时修改 WE 壁纸的自定义属性（颜色、开关、滑块等），重启后依然保留。
- **会话级服务**：随图形会话启动和退出，重启或重新接入显示器后自动恢复上次的壁纸。

## 快速上手

### 1. 准备环境

- 运行 niri Wayland Session。
- 播放视频/GIF 需要系统装有 `libmpv`（`libmpv.so.2`）。
- 显卡驱动需支持 EGL / GLES 3（转场动画、shader、WE scene 都依赖它）。没有 EGL 时只能显示图片。
- 从源码编译需要 Rust 1.96+、pkg-config、C/C++ 编译器以及 Wayland 和 libpulse 开发文件。Scene 渲染需要 shaderc 运行库。

### 2. 安装

从 [GitHub Releases](https://github.com/mengdehong/Misari/releases) 下载 wallpaperd 的 Arch Linux 64 位安装包，其中包含壁纸管理器和网页壁纸运行库。安装后可从应用菜单打开 Misari Wallpapers。

从源码安装 Misari 和 wallpaperd 的完整版本，在仓库根目录运行 `./install.sh`。在 Arch Linux 上，`./install.sh --install-deps` 会按打包清单补齐依赖及视频加速插件。默认安装 release 版本，需要 `strip` 或 `llvm-strip` 移除 `libcef.so` 的调试信息。

只需要 wallpaperd 后台服务时，运行下面的命令。

```sh
cd tools/wallpaperd
cargo build --locked --release

install -Dm755 target/release/wallpaperd ~/.local/bin/wallpaperd
install -Dm644 configs/wallpaperd.service ~/.config/systemd/user/wallpaperd.service
```

确认 `~/.local/bin` 在你的 `PATH` 中。

### 3. 启动后台

从应用菜单打开 Misari Wallpapers 时会按需启动后台，关闭窗口后壁纸继续播放。在「设置 → 后台引擎」可以开启「登录时启动」，也可以重启所有正在使用的壁纸引擎。

使用 Misari 的 niri 登录会话时，开关会配置下次登录的 XDG 启动项。已启用旧 `wallpaperd.service` 的安装会显示为开启，关闭时会一并取消该服务的登录启动。此时正在运行的后台继续播放。

如果希望由 systemd 托管后台，可以单独启用 `wallpaperd.service`：

先确保 systemd 用户服务能拿到图形会话的环境变量。通常在 niri 配置里（或会话启动脚本中）加一行：

```sh
systemctl --user import-environment WAYLAND_DISPLAY XDG_RUNTIME_DIR NIRI_SOCKET
dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_RUNTIME_DIR NIRI_SOCKET
```

然后启用服务：

```sh
systemctl --user daemon-reload
systemctl --user enable --now wallpaperd.service
```

> 只想先试一下？可以不装服务，在一个终端里运行 `wallpaperd serve`，在另一个终端里发命令。

### 4. 设置第一张壁纸

```sh
wallpaperd status                       # 查看屏幕名称（如 DP-1）
wallpaperd set ~/Pictures/wallpaper.jpg
```

不加 `--output` 就作用于所有屏幕。常见用法：

```sh
# 视频壁纸，限制 30 帧，淡入切换
wallpaperd set ~/Videos/loop.mp4 --output DP-1 --fps 30 --transition fade

# 暂停 / 恢复 / 调整音量
wallpaperd pause
wallpaperd resume
wallpaperd playback --mute false --volume 50

# 重启指定屏幕的壁纸引擎，省略 --output 时重启全部
wallpaperd restart-engine --output DP-1

# 清除壁纸
wallpaperd release --output DP-1
```

| 选项 | 说明 | 默认 |
| --- | --- | --- |
| `--output` | 指定屏幕，省略为全部 | 全部 |
| `--fit` | `cover` 铺满裁切 / `contain` 完整显示 / `stretch` 拉伸 | `cover` |
| `--transition` | `cut` `fade` `disc` `honeycomb` `spiral` `stripes`（动画 1 秒，需 EGL） | `cut` |
| `--fps` | 帧率上限（1–240） | 30 |
| `--mute` / `--volume` | 静音 / 音量 | 静音 / 100 |

视频与 GIF 自动循环。

## 找到并使用你的壁纸

在 niri 的 Wayland 会话中运行 `wallpaperd ui`，即可打开基于 GPUI 的壁纸库。此命令需要带 `ui` 功能的版本。

![已导入的场景、视频和网页壁纸，以及选中项目的详情](../../docs/screenshots/wallpaper-library.png)

把壁纸放进目录（例如 `~/Pictures/Wallpapers`），在配置里声明（见下节），然后：

```sh
wallpaperd list
```

```text
NAME      TYPE   PATH
lake.jpg  image  ~/Pictures/Wallpapers/lake.jpg
星空      scene  ~/Steam/steamapps/workshop/content/431960/123
```

`PATH` 列可以直接交给 `wallpaperd set`：

```sh
wallpaperd set local:~/Pictures/Wallpapers/lake.jpg
```

Steam Workshop 中订阅的 Wallpaper Engine 壁纸（素材目录 431960）会被自动发现。

## 配置（可选）

配置文件为 `~/.config/misari/wallpaperd.toml`。手动修改后需重新启动后台进程。由 systemd 托管时可用 `systemctl --user restart wallpaperd`。路径支持绝对路径或 `~/` 开头。

```toml
asset_dirs = ["~/Pictures/Wallpapers"]    # 壁纸目录，供 list 扫描
default = "~/Pictures/Wallpapers/default.jpg"  # 没有已保存选择时使用
fit = "cover"
transition = "fade"
pause_on_session = true      # 锁屏/休眠时暂停
pause_on_fullscreen = true   # 有全屏窗口时暂停
mute_on_other_audio = true   # 其他程序发声时静音
media_integration = true     # 把正在播放的音乐信息传给支持的 WE 壁纸

[playback]
fps = 30
mute = true
volume = 100

[wallpaper_engine]
# assets = "/path/to/Steam/steamapps/common/wallpaper_engine/assets"

# 为某块屏幕单独设置（名称见 wallpaperd status）
[outputs."DP-1"]
default = "~/Pictures/Wallpapers/portrait.jpg"
fit = "contain"
```

壁纸选择会保存在 `~/.local/state/misari/wallpaperd/`，重启后自动恢复；你手动 `release` 的屏幕会保持空白。命令行里显式给出的 `--fit`、`--transition` 优先于配置。

## 自动轮播与收藏

原生界面的底部播放栏支持上一张、下一张和顺序／随机切换。直接应用资源库壁纸时，以资源库为切换范围；在列表页点击「播放此列表」或条目的播放按钮，则从该列表中切换。搜索、筛选和浏览其他列表保留当前播放范围。

点击播放栏的队列图标可查看当前范围、选择壁纸，以及开启「自动轮换」并设置间隔。暂停会冻结壁纸与轮换计时，恢复后继续剩余时间；随机模式的上一张返回本次会话中实际播放过的壁纸。点击播放栏里的来源名称可定位到对应列表或资源库。

手动操作：

```sh
# 导入目录、收藏、建播放列表
wallpaperd library-edit '{"action":"import","path":"/home/you/Pictures/Wallpapers"}'
wallpaperd library-edit '{"action":"favorite","asset_id":"local:/home/you/Pictures/Wallpapers/lake.jpg","favorite":true}'
wallpaperd library-edit '{"action":"create_playlist","name":"工作"}'      # 返回新列表 ID，如 playlist:1
wallpaperd library-edit '{"action":"playlist_members","id":"playlist:1","members":["local:/home/you/Pictures/Wallpapers/lake.jpg"]}'

# 每 5 分钟顺序轮播 playlist:1
wallpaperd rotation '{"source":"playlist:1","enabled":true,"mode":"ordered","interval_seconds":300}' --output DP-1

# 立刻切下一张
wallpaperd next --output DP-1
```

## Wallpaper Engine 壁纸

支持传入项目目录、`project.json` 或 `we:/绝对路径`：

```sh
wallpaperd set ~/.local/share/Steam/steamapps/workshop/content/431960/123456789
```

| 类型 | 说明 |
| --- | --- |
| video | 直接用 libmpv 播放，无需 WE 本体或公共 assets |
| scene | 内置渲染器，支持粒子、模型、文字、脚本、音频响应、光照等 |
| web | 通过 Chromium（CEF）渲染，Arch 安装包和 `./install.sh` 均包含运行库 |
| application | 默认关闭。安装 Wine、gamescope 等运行工具后，在壁纸管理器设置中启用「允许应用壁纸运行 Windows 程序」 |

### 调整壁纸属性

```sh
wallpaperd properties <项目路径>                          # 查看可调属性和当前值
wallpaperd set-properties <项目路径> '{"musicbar":false}'   # 修改
wallpaperd set-properties <项目路径> '{"musicbar":null}'    # 恢复默认
```

颜色用 `[r,g,b]` 或 `"r g b"`（0–1 浮点），开关用布尔值，滑块用数字。修改会被保存。

### 播放网页壁纸

使用 [完整安装方式](#2-安装) 后，网页壁纸和其他壁纸一样在管理器中选择。运行库在第一次播放网页壁纸时载入，支持鼠标互动、音频可视化和音乐播放信息。

## 其他功能

- **鼠标交互**：壁纸可以接收鼠标事件（适用于 shader、scene 和 web 壁纸），坐标会自动适配缩放与旋转。
- **多屏同步**：多块屏幕播放同一个视频、shader 或 scene 时，进度自动同步（Web 壁纸除外）。
- **导出当前画面**：`wallpaperd snapshot --output DP-1` 输出当前壁纸的 PNG，可用于锁屏或概览背景。
- **音乐联动**：通过 MPRIS 把歌名、封面、播放进度传给支持的 scene/web 壁纸；设置 `media_integration = false` 可关闭。
- **事件订阅**：`wallpaperd subscribe` 持续输出状态变化，方便脚本使用。

## 自己写 shader 壁纸

保存为 `.frag` 文件后用 `wallpaperd set` 即可。写法类似 Shadertoy：只需提供 `mainImage`，无需 `#version`、`main` 和 uniform 声明；单 pass，不支持 `iChannel`，文件不超过 1 MiB。

```glsl
void mainImage(out vec4 color, in vec2 fragCoord) {
    color = vec4(fragCoord / iResolution.xy, 0.5 + 0.5 * sin(iTime), 1.0);
}
```

可用变量：`iTime`（播放秒数，暂停时不走）、`iResolution`（像素宽高）、`iFrame`（帧序号）、`iMouse`（鼠标位置与点击）。

## 常见问题

- **壁纸库的键盘或输入法失灵**。如果搭配尚未内置 wallpaperd 输入兼容设置的旧版 Misari niri，在 niri 配置的 `agent` 块中加入 `hide-seat-from "wallpaperd"`，然后重新打开壁纸库。
- **`set` 提示连接失败**：打开设置检查后台状态，或在图形会话的终端运行 `wallpaperd serve` 查看启动错误。由 systemd 托管时，也可用 `journalctl --user -u wallpaperd -e` 查看日志。
- **视频无法播放**：确认系统已安装 `libmpv`（`libmpv.so.2`）。
- **转场/shader/WE scene 不工作**：需要 EGL 1.5 与 GLES 3，检查显卡驱动。
- **网页壁纸打不开**：确认使用包含网页壁纸运行库的完整安装方式。
- **找不到屏幕名称**：运行 `wallpaperd status`。
