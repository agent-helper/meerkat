# Host photo attachments v1

手机发图（上传、引用、清理）见下；会话里已有的图（含桌面发的和 agent 历史里的）见「历史图片」。

Photo transfers use the authenticated Iroh connection to the Host. On iOS, uploads and original-image downloads use authorized bulk streams. Thumbnail requests use the MOBILE control stream. See [resource grants and streams](connectivity-v1.md#附件授权与流).

The examples below describe attachment operations and metadata. In the MOBILE protobuf messages, `Put.chunk` and `ImageResult.data` carry raw bytes in chunks up to 256 KiB. Bulk streams have their own framing and chunk limits. See [control.proto](../../proto/meerkat/v1/control.proto) and [catalog.proto](../../proto/meerkat/v1/catalog.proto).

## Discovery and limits

`{"type":"control","id":"options","request":{"type":"options"}}` returns `attachments.version:1`, `epoch`, `chunk_bytes:262144`, media types `image/jpeg` / `image/png`, `max_image_bytes:512000`, `max_message_bytes:512000`, `max_count:4`, dimensions ≤8192 and ≤16 million pixels, expiry 86400 seconds. Resize/compress on iOS before uploading, to the budget these advertise (the phone reads it from `options`, never hard-codes it). SHA-256 is 64 lowercase hex characters of the complete original binary image. Counts and byte totals apply to each create/send/enqueue.

Conversation/catalog `capabilities.images` gates photo controls, together with `send` or `enqueue`. Owned Claude streaming CLI and Codex app-server (stdio and shared daemon) support images. Running conversations may enqueue; send still requires idle. External history that nothing holds takes images with its first `send`, which joins it. Occupied external sessions and read-only/fork-offer sessions do not support photo submission (`external_control_unsupported` or `resume_required`). No terminal keystroke or text-path fallback is used. Model-level image refusal is reported through existing execution failure delivery; Host cannot guarantee that a user-selected/custom model supports vision.

## Upload, retry, reference

First obtain current epoch. Send sequential chunks (≤`chunk_bytes`, 262144 binary bytes each); the outer `id` correlates replies, while `upload_id` is a stable, device-scoped upload idempotency key. Repeat identical chunks after timeout, including the final chunk. Same key with different MIME, length, hash, or bytes returns `id_conflict`. Out-of-order or overlapping chunks are rejected; use the returned `next_offset`. An expired upload must start again from zero. A bad checksum/decode removes the failed upload.

```json
{"type":"control","id":"chunk-1","request":{"type":"attachment","epoch":"HOST_EPOCH","request":{"type":"put","upload_id":"PHONE_UPLOAD_UUID","media_type":"image/png","bytes":12345,"sha256":"64_LOWERCASE_HEX","offset":0,"chunk":"<raw bytes>"}}}
```

The normal control reply contains `attachment_id`, `next_offset`, `complete`, and (only after full checksum/format/decode validation) `attachment` metadata: `id`, `media_type`, `bytes`, `sha256`, `width`, `height`. Partial uploads cannot be referenced. Client filenames and paths are never accepted. Upload reservations are bounded to 64 entries and 16 MiB per Host, shared across authenticated devices. Attachments are scoped to the uploading authenticated device, never to a phone-supplied device field.

```json
{"type":"control","id":"send-rpc","request":{"type":"send","id":"SEND_UUID","epoch":"HOST_EPOCH","provider":"codex","session_id":"NATIVE_SESSION","text":"What is in this photo?","attachments":["ATTACHMENT_ID"]}}
```

Set `text:""` for image-only; use `type:"enqueue"` with the same fields to queue. Reusing a successful send/enqueue mutation `id` with identical arguments returns its retained receipt and does not send twice. Different arguments return `id_conflict`. Retry the original mutation after a control timeout; do not mint a new id. Upload idempotency and send idempotency are separate. Images may be referenced by more than one turn. Duplicate IDs within a turn are rejected. `create` takes the same `attachments` (and `text:""` with them) for the new session's first message; `options` advertises `attachments` before any session exists. `steer` remains text-only.

Codex receives `turn/start.input` text and `image` blocks with a `data:MIME;base64,...` URL. Claude receives stream-json `user.message.content` text and `image` blocks with a base64 `source`. The 512,000-byte limit (per photo and per message) is Claude Code's own image byte budget: Claude Code re-encodes a larger image as JPEG before sending it and saves that copy in its session file, so the photo would come back in history under a different `id` (the phone reads it again, and briefly gets `image_not_found`). Desktop-sent images use the same limit; see [image size verification](../archive/verification/2026-10-26-image-send-limits.md).

## Staging and cleanup

Queue rows and `message` receipt status include `attachments` metadata, never base64. Photo bytes and metadata are in memory, cleared on Host restart; replies after restart use `host_restarted`. Clients must retain local originals until send acceptance. This is temporary staging, not a durable photo library. Staged bytes are not read back by clients: once a turn is sent, its photo shows in the conversation as a history image (below). Only the uploading device can reference or delete the ID.

```json
{"type":"control","id":"delete-1","request":{"type":"attachment","epoch":"HOST_EPOCH","request":{"type":"delete","attachment_id":"ATTACHMENT_ID"}}}
```

Delete removes staging bytes and makes future references fail; already accepted queued/active turns retain their validated input copy. Expired entries are removed on attachment operations; capacity stays strictly bounded when idle. Completed/cancelled/failed turn input copies release base64 on the next State update. Host restart frees all staging data. No temporary files or client-controlled filesystem paths are created.

Errors use existing `result:"rejected",error:CODE`. Attachment errors include `invalid_attachment`, `invalid_image`, `attachment_checksum`, `attachment_incomplete`, `attachment_not_found`, `invalid_offset`, `id_conflict`, `attachment_capacity`, `too_many_attachments`, `duplicate_attachment`, `attachments_too_large`; normal epoch/session/control errors remain in force. Do not retry validation errors unchanged.

## 历史图片

会话里的图片（手机发的、桌面发的、agent 历史里已有的）都挂在消息上，不再单独成列。catalog `detail` 的每条消息和 control `conversation` 快照里的每条消息，有图时带 `images` 数组（按在消息中的顺序，最多 4 张），没有图的消息不带这个字段：

```json
"images": [
  {"id":"Zm9vYmFy","media_type":"image/png","bytes":183204,"width":1600,"height":900},
  {"id":"YmF6cXV4","unavailable":true}
]
```

- `id`：图片字节 SHA-256 的前 8 字节，URL-safe base64、无填充。同一张图在同一会话里 `id` 不变，可以做缓存键。
- 可用的图有 `media_type`（`image/png` 或 `image/jpeg`）、`bytes`（原图字节数）、`width`、`height`（按 EXIF 方向转正后显示的尺寸）。
- `unavailable: true` 的图（格式不支持或数据损坏）只有 `id`，手机显示「图片不可用」占位。
- `images` 只带元数据，不带图片数据；`images` 变化会改变该消息的 `v` 标签。

### 取图：catalog `image`

```json
{"type":"catalog","id":"img-1","request":{"type":"image","provider":"claude","session_id":"SESSION","index":4,"image_id":"Zm9vYmFy","variant":"thumbnail","offset":0}}
```

- `variant`：`thumbnail` 是长边 1024 px 的 JPEG（质量 80，按 EXIF 方向转正）；有透明部分（如窗口截图的阴影边距）时是保留透明的 PNG，与原图一样透出背后的底色，PNG 超过 512000 字节才退回透明部分垫白的 JPEG；按 `media_type` 解码。原图长边不超过 1024 时缩略图就是原图（原格式、原字节）。`original` 是原图字节。手机列表和气泡用 `thumbnail`，点开看大图才取 `original`。
- 回复：`{"image_id","variant","media_type","bytes","width","height","offset","next_offset","complete","data"}`。`media_type`、`bytes`、`width`、`height` 描述这个版本（缩略图的 `bytes` 与 `images` 里的原图 `bytes` 不同）。`data` 是这一块的原始字节（protobuf `bytes`），每块不超过 262144 字节（256 KiB）。
- 分块：从 `offset: 0` 起，下一次请求的 `offset` 取回复的 `next_offset`，直到 `complete: true`；把各块拼起来就是完整版本，总长等于 `bytes`。`offset` 等于 `bytes` 时回复空 `data`；超过 `bytes` 是 `invalid`。
- 查找：`index` 是手机看到这张图的消息位置，Host 先看那条消息；找不到就按 `image_id` 搜整个会话（`detail` 带 `activity: true` 时 `index` 把工具活动也算进去，不一定等于消息序号）。图片按 `image_id` 认，同一会话里相同内容的图只算一张。
- 缓存：Host 在内存里按最近使用缓存读过的版本（共 32 MiB，不落盘），后续各块直接从缓存切，不再读会话文件、不再生成缩略图。一张图没命中而读了会话时，同一会话其他图的原图也一并放进缓存（从最新的起，最多占一半），手机接着读下一张就不用再读整个会话；缩略图没命中时先用缓存里的原图生成。缓存满了丢最久没用的；比整个缓存还大的图不缓存，每块都要重新读。
- 错误码：会话不存在 `not_found`；会话里没有这个 `image_id` `image_not_found`；图是 `unavailable` 的（或缩略图生成失败）`image_unavailable`；`offset` 超过 `bytes`、`session_id` 超过 256 字节、`image_id` 超过 16 字节 `invalid`。会话读取失败沿用 `read_failed` 等 catalog 错误。手机遇到 `image_not_found` 时重新拉一次 `detail`（每张图一次），拿到这条消息的图现在的 `id`，不拿旧 `id` 重试。
- 上限：手机发图经 `options` 的 `attachments` 公布，单张和每条消息都是 512 000 字节，与桌面发图的单张上限相同（理由见上文）；桌面发图另限长边 2000 px。
