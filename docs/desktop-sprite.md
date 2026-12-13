# 自定义桌面精灵

## 导入和播放

1. 打开 **Settings → 桌面宠物 → 自定义精灵**。点 **选择文件…**，也可以把本地文件拖到这页。素材保存在这台电脑的 Meerkat 配置目录中，导入无需连接 Host。
2. 选择一张 PNG、一个 8-bit APNG 或 GIF，或多选同一组编号 PNG。PNG 序列要求每帧画布同样大，文件名以数字结尾，例如 `sprite_0001.png`。序列按数字排序，默认 15 fps，可在预览时改成实际帧率。APNG 和 GIF 使用素材的帧时长，单帧时长限制在 20 毫秒到 60 秒。
3. 在页首预览角色，切换浅色、深色背景检查边缘。点 **使用这个精灵** 保存并选中 **自定义**，或点 **取消** 放弃这次导入。角色下拉框可以切回内置狐獴或海獭。再次保存会替换之前的自定义素材。
4. 导入动画后，在 **显示 → 播放方式** 选择 **循环** 或 **点击播放**。循环会在桌面精灵可见且动画开启时连续播放。点击播放从第一帧开始，播完回到第一帧，这个模式下可通过托盘或精灵的右键菜单打开 Meerkat。关闭 **播放动画** 会停在当前帧，重新打开后接着播。隐藏桌面精灵也会暂停播放。单张图片一直显示同一个姿势。

推荐带 alpha 的 PNG 或 APNG。GIF 可以保存硬边透明，毛发、柔边和阴影在 APNG 中更自然。导入器等比缩放每帧并居中放进 256×256 透明画布，桌面上以 128 logical points 显示。素材最多 120 帧，原文件合计最多 32 MiB，源帧宽高各最多 2048 像素，累计解码像素最多 64 Mi 像素。触及上限时，可以先缩小源帧、缩短片段或降低采样帧率。

## 从视频制作透明动画

1. 在剪辑工具中截取你有权使用的短片段。先试 1–3 秒，尽量选主体完整、少遮挡的镜头。准备连续循环时，找起止姿势和速度接近的片段，来回播放检查接缝。只有一个明确动作的片段适合设为 **点击播放**。
2. 在 DaVinci Resolve 的 Fusion 中抠出主体。普通背景可以用 Resolve Studio 的 **Magic Mask** 从清晰帧向前后跟踪，绿幕或蓝幕可用 **Delta Keyer**，短片段也可以手动画带关键帧的 Polygon。检查运动模糊、转身和遮挡处的 alpha，临时叠在浅色、深色底上检查漏抠和边缘杂色。 [Fusion 工具说明](https://www.blackmagicdesign.com/products/davinciresolve/fusion)
3. 整段用同一个方形透明画布，先在剪辑工具里固定脚底或坐姿底部的位置，再给耳朵、尾巴和举手留出余量。逐帧裁成各自的轮廓再居中会造成抖动。建议先按 256×256 输出，缩到实际桌面显示尺寸预览。
4. 导出带 alpha 的编号 PNG 序列，任选一帧在支持透明背景的查看器中确认。可以把序列直接导入 Meerkat。已经有带 alpha 的 MOV 时，可以在剪辑工具里转出同样的 PNG 序列。桌面端导入的是转换后的图片素材。
5. 如果希望分享或上传单个文件，可以用 FFmpeg 把序列打包成 APNG。下面假设原序列以 30 fps 导出、从第 1 帧开始，成品采样为 15 fps，保留原动作时长。想保留 30 fps，可去掉 `-vf fps=15`。 [FFmpeg APNG 文档](https://ffmpeg.org/ffmpeg-formats.html#apng)

```sh
ffmpeg -framerate 30 -start_number 1 -i 'sprite_%04d.png' \
  -vf fps=15 -pix_fmt rgba -plays 0 -f apng sprite.apng
```

## 用现成素材试导入

下载 Wikimedia Commons 上[弹跳沙滩球的原始 PNG](https://commons.wikimedia.org/wiki/File:Animated_PNG_example_bouncing_beach_ball.png)，在精灵设置里导入。这个 APNG 的扩展名是 `.png`，Meerkat 会自动识别其中的动画。保存后可试连续循环、暂停再继续、切换内置角色再切回，以及重启后恢复。

开发者可在仓库根目录用相同的素材运行导入测试，验证透明度、帧数据和落盘后的读取：

```sh
curl -fL 'https://upload.wikimedia.org/wikipedia/commons/1/14/Animated_PNG_example_bouncing_beach_ball.png' \
  -o /tmp/meerkat-beach-ball.png
MEERKAT_TEST_APNG=/tmp/meerkat-beach-ball.png \
  cargo test -p meerkat --test custom_sprite imports_downloaded_apng_with_alpha -- --ignored --nocapture
```
