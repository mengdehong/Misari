# GalScaler 局域网串流

在电脑上运行游戏，用同一局域网内的浏览器或 Android 客户端播放画面和声音。电脑需要支持 H.264 硬件编码的驱动和 FFmpeg（VA-API 或 NVENC），以及 PipeWire、`pipewire-pulse`、`pw-loopback`、`pactl` 和 `parec`。

## 开启连接

1. 在 GalScaler 桌面端打开「全局设置」，打开「局域网连接」右侧的开关。
2. 首次开启时设置 6–64 个字符的连接密码，点击「保存并开启」。
3. 点击「连接地址」一栏中的网址即可复制。默认使用电脑的局域网 IPv4 地址和 `9771` 端口。

用浏览器打开连接地址，或在 Android 客户端选择「手动连接」并输入地址，再输入电脑上设置的密码。电脑安装 Avahi 并提供 `avahi-publish-service` 时，Android 客户端也可以自动发现设备。Android 客户端支持记住密码，并可在「连接详情」里打开「启动时自动连接」。

HTTP 信令使用明文传输，请在可信的局域网内使用。关闭局域网连接或修改密码会断开当前串流。

## 播放游戏

连接后，在游戏库点击游戏的播放按钮。从 Android 客户端或浏览器远程启动的游戏会在电脑上离屏运行，画面和声音只在客户端播放。

已经在电脑桌面上启动的游戏，需要在启动时同时开启画质增强和局域网服务，才能接入串流。客户端进入游戏后，电脑会收起游戏窗口并停止播放游戏声音。退出播放器或断开连接后，游戏会继续在后台运行。回到电脑后，在 GalScaler 游戏库点「在电脑上继续」即可恢复游戏窗口和声音。

- 轻点选择或推进剧情，长按打开右键菜单。
- 上下滑动滚动回看，横向滑动模拟鼠标拖拽。
- Android 客户端点封面可打开游戏详情。可以收藏并置顶游戏，上滑查看游玩时间、上次游玩日期和已匹配的作品资料。
- 在游戏详情里可以调整增强算法和帧率。修改后可单独「保存」，也可点「保存并开始」。正在运行的游戏会在下次启动时应用新设置。

## 指定监听地址

需要指定 IP 或端口时，可以在 `tools/galscaler` 完成 release 构建后前台启动。若后端已在运行，先在游戏内存档，再用 `./target/release/galscaler shutdown` 结束现有会话和后端。将示例中的 IP 换成电脑的局域网地址。

```sh
./target/release/galscaler serve --listen 192.168.1.20:9771
```

前台启动默认使用已保存的连接密码，也可以用 `GALSCALER_PASSWORD` 指定本次启动的密码。

## 构建 Android 客户端

客户端支持 Android 8.0 及以上。可直接下载 [GalScaler 发布页](https://github.com/mengdehong/Misari/releases) 上的 Android 安装包。从源码构建时，准备 Go、JDK、Android SDK 和 NDK，在 `tools/galscaler/mobile` 执行以下命令。安装包位于 `dist/android/`。

```sh
go run github.com/egoist/mygo/cmd/mygo@v0.10.0 build -platform android
```
