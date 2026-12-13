# FFI 显式取消验证（2026-11-07）

继 [初轮 G0 矩阵](matrix.md) 中的失败后，新增最小 FFI 扩展已在 macOS Swift 和 iPhone 13 验证。原始数值见 [cancellation-evidence.json](cancellation-evidence.json)。**这是实验能力验证，G0 整体仍未放行，产品代码未接入。**

## 已验证的路径

新增 `CancellationHandle` 和 `connect_cancellable`、`read_exact_cancellable`、`write_all_cancellable`。Swift 用 `withTaskCancellationHandler` 在 `onCancel` 同步调用 handle 的 `cancel()`；Rust `select!` 丢弃对应 pending future。取消 handle 为一次性状态，取消发生在订阅前也不会丢失，重复取消幂等。不手改生成的 Swift，不修改 iroh core。

stream 操作在读取/写入期间被取消时发送 STOP_SENDING / RESET，不能从已部分消费的 framing 中继续；新接口的单次 buffer 上限为 1 MiB，探针按 64 KiB 写入。等待 stream mutex 时也可以取消该次等待；没有取得锁的调用不终止其他调用持有的 stream。调用者仍须停止其余操作并释放所有相关对象。

endpoint 清理顺序为：通知取消 → 等待相关调用和诊断 watchdog 结束 → 关闭已建立的测试 connection → 离开所有 owner 的作用域。**失败 dial 的取消路径不先调用 graceful `Endpoint.close()`**，从而使用上游已有的最后一个 owner drop/abort 行为。若残留 endpoint clone、watcher、任务捕获或其他 owner，这个证明不成立；不能将此实现说成任意引用条件下的强制关闭 API。

| 平台 | dial/read/背压 write | 取消返回 | 从取消到全部 UDP 地址可重新 bind |
|---|---|---|---|
| macOS Swift | 各 3/3 PASS | 0.16–0.65 ms | 7.25–9.81 ms |
| iPhone 13 | 各 3/3 PASS | 0.10–4.90 ms | 5.93–13.53 ms |

每轮先证明操作仍 pending；write 还检查已完成 chunk 计数在观测窗口不增长，确认背压。取消通过 Swift `Task.cancel()` 发起，必须收到 `operation cancelled`，取消返回和 socket 重新绑定都断言 `< 1 s`。读/写另检查对端 STOP_SENDING / RESET 错误码为 1。dial 检查 2 个 UDP socket，read/write 两端合计检查 4 个，包括 IPv4/IPv6。watchdog 只是失败时避免无限等待，触发后无法通过 1 s 断言。

Rust 侧先运行缺少接口的失败测试，再新增实现：6 个取消测试通过（含订阅前取消、mutex 等待取消不影响持锁读取），固定 FFI 的完整 library 测试 32/32 通过，`cargo clippy --locked --lib --tests -- -D warnings` 通过。新增接口后的 Swift direct 与本地 relay echo/exporter 也各 3/3 通过。

## 真实 iPhone 后台 / 前台

用户完成三轮“主屏幕约 15 秒 → 打开探针”。实际事件序列为 READY generation 1 → background → 清理 PASS → READY generation 2，连续到 generation 4。取消返回 0.55–2.14 ms，每轮 4 个 UDP socket 在 13.34 / 20.16 / 15.60 ms 可重新 bind；对端均收到 STOP_SENDING。清理日志在后台事件同一秒写入，前台建立新连接后才发出下一次 READY。

这是 iPhone 本机两个 endpoint 的真实 OS 生命周期对照，解决了“进入后台能否触发 FFI 取消并完成该所有权拓扑下的释放”问题。它不表示跨网后台重连、产品游标恢复、共享 endpoint 或全部运行时 task 已验收。

## 复核与故障注入

独立复核发现原探针抛错后会跳过 task join，且后台 watchdog 创建得太晚。先注入错误复现：dial/write 断言失败后各残留 2 个测试 task；禁用取消转发后后台诊断超过 6 s 仍不结束。修正为统一 error cleanup（保留原错误、取消 pending、关闭连接、await 所有测试 task）和在取消事件发出时独立计时的 watchdog。

macOS 最终故障注入三项通过：dial/write 原始错误被保留、测试 task 计数归零、socket 可重新 bind；断开取消转发时约 2.17 s 有界报错并清理。iPhone 的同三项最终故障注入也通过，缺失取消转发约 2.11 s 报错并清理，测试 task 计数为零、socket 可重新 bind。这个故障诊断 PASS 只表示正确识别失败并收尾，不把超过 1 s 的操作算作取消成功。正常 9 项也已重新通过。真实 scenePhase 三轮证据采于 watchdog 加固前，事件接入未变；加固后的故障/正常路径另行回归。

## 没有改变的事实

- 未接显式 handler 的旧 `Task.cancel()` 依然不传播；不能只升级 native library 而保留旧调用方式。
- 正常 graceful close 的约 3 s QUIC drain 和“中断 close 再 drop”失败没有被修改，也没有偷偷放宽 1 s 判据。正常关闭和取消后的所有权释放是不同路径。
- 真实 socket 释放与已 await 的操作完成是直接证据；未对上游运行时所有内部 task、共享 endpoint 多会话或 watcher 进行全量 census。
- 本轮为 loopback 生命周期对照，不新增公网打洞结论。真实 iOS 后台/前台验证独立记录，不能用这里的 `Task.cancel()` 人工调用替代 OS 事件。

## 复现

按 [README](../../../../tools/connectivity-validation/README.md) checkout 固定 FFI commit，以 `git apply --unidiff-zero` 应用 [FFI 补丁](../../../../tools/apple-iroh/patches/iroh-ffi.patch)（已从历史 swift/exporter.patch 迁出，包含三项扩展及 Rust 测试）。已确认补丁从固定原始文件可精确重建本次测试源码。源码构建 static library 并重新生成 Swift，不能混用旧 binding。

- Rust：`cargo test --locked --lib cancellation_g0_tests -- --nocapture`，然后完整 `cargo test --locked --lib` 与上述 clippy。
- macOS：同套生成的 `iroh_ffi.swift`、`swift/ExplicitCancellationProbe.swift` 和 macOS `libiroh_ffi.a` 编译为 CLI，传入 `fixtures/binding.json` 中公开的 `network_id`；不需要公网 relay 或私钥。
- iPhone：`make_project.py` 生成隔离项目，使用同套 iOS static library；`--explicit-cancel-auto` 自动执行 9 个 case，结果写入 App Documents。
- `--lifecycle-auto` 进入真实 scenePhase 测试：READY 后回到主屏幕触发 `.background` 取消，回前台建立新连接；不把杀进程替代后台事件。

扩展必须保留这些针对行为的回归测试。若未来适配层引入更多引用、共享 endpoint 或后台 watcher，应在相同所有权拓扑下重新验证，不能沿用本次单 owner 数值直接承诺产品行为。
