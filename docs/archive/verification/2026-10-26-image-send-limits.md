# 桌面发图上限实测

日期：2026-10-26。平台：macOS 27.0.1（26A434，arm64）。Claude Code：2.1.310（`~/.local/bin/claude`）。
Codex：codex-cli 0.164.0，stdio app-server（没有经过共享 daemon）。
设计：`docs/superpowers/specs/2026-10-26-conversation-images-design.md`；计划 Task 5 Step 5。

## 结论

- 上限：长边 `MAX_EDGE` = 2000 px，单张 `MAX_BYTES` = 512 000 字节，所有 provider 都用这一个值。
- 512 000 字节是 Claude Code 自己的字节预算。超过它的图，Claude Code 会重新编码成 JPEG 再发送，
  会话文件里存的也是这份 JPEG，重新读出的 `id` 就与发送时不同（见下文第一轮实测）。
  在预算以内，Claude Code 原样发送、原样保存，所以 Meerkat 发出的图与会话文件里读回的图是同一份，`id` 不变。
- Codex 原样发送并保存图片，`id` 不变。
- `prepare`：PNG / JPEG 在两个上限以内就原样发送；否则先缩到长边 2000 px。仍是 PNG 且超限时转 JPEG，
  依次试质量 85、75、60。都放不下时，每次把边长缩到 3/4，再试这三档，直到放得下。

## 第二轮实测：上限 512 000 字节

`cargo test --bin meerkat reads_a_large_image -- --ignored --nocapture`。两个测试都在 `live_test::Project`
里运行，结束后删除了 Claude 的项目目录和 Codex 的 thread（`thread/delete`）。

图片：2000×1500 的 PNG，红色底加强噪声（R 128–191，G、B 0–63），10 205 363 字节。
`prepare` 在 2000×1500 下三档质量都放不下，缩到 1500×1125 后得到 JPEG，426 564 字节，接近上限。
问题："What is the dominant color of this image? Answer with one word."

| Agent | 发送的图 | 回复 | 会话里存的图 | `id` |
|---|---|---|---|---|
| Claude Code | JPEG 1500×1125，426 564 字节 | "Red" | JPEG 1500×1125，426 564 字节 | 相同（`fpxWDl2eWoE`） |
| Codex | JPEG 1500×1125，426 564 字节 | "Red" | JPEG 1500×1125，426 564 字节 | 相同（`fpxWDl2eWoE`） |

两边都没有报错，也没有拒绝。

单元测试 `prepare_shrinks_what_no_jpeg_quality_fits`：2000×2000 的全幅随机噪声 PNG 经 `prepare` 后得到
JPEG，长宽相等且小于 2000，大小不超过 512 000 字节。

## 第一轮实测：上限 3 670 016 字节（3.5 MiB）

最初的上限是长边 2000 px、单张 3 670 016 字节。图片：红色底加噪声的 PNG（R 200–203，G 20–21，B 20）。
经过 `prepare` 后字节不变，仍是 PNG。

| Agent | 发送的图 | 回复 | 会话里存的图 | `id` |
|---|---|---|---|---|
| Codex | PNG 2000×1500，3 520 272 字节 | "Red" | PNG 2000×1500，3 520 272 字节 | 相同（`wWPA-05rdU4`） |
| Claude Code | PNG 2000×1500，3 520 272 字节 | "Red" | JPEG 2000×1500，60 100 字节 | 不同（`wWPA-05rdU4` → `eTjRr5Vv4co`） |
| Claude Code | PNG 600×400，283 446 字节 | "Red" | PNG 600×400，283 446 字节 | 相同（`2jKto1RCWTo`） |

两边都接受了大图，也都读出了图的内容。但 Claude Code 存下的是它自己重新编码的 JPEG，`id` 变了。
设计里要求「图片从内存换成会话文件里的那一份时 `id` 不变，不闪也不重拉」，所以上限改为 512 000 字节。

## Claude Code 的图片处理（2.1.310）

从安装包内嵌的 JS 读出的处理流程（混淆后的函数名为 `JS`、`lze`、`r1o`）：

1. 长边超过 2000 px，或字节数超过 `targetRawSize` = 3 932 160（3.75 MiB）时，先缩放或重新编码。
2. 结果仍超过字节预算 `QZ` = 512 000 时，改成 JPEG，二分查找不超过 90 的最高质量，使大小不超过这个预算。
   比较的是原始字节数（不是 base64），判断条件是「大于 512 000」，所以恰好 512 000 字节的图不会被重新编码。
3. 发给模型、写进会话 JSONL 的都是处理后的这一份。

Claude Code 升级后这个预算可能改变，届时重跑上面两个 live 测试即可确认。

Windows 尚未验证。
