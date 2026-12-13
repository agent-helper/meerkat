# iroh 跨端隔离验证

产品构建使用 [Apple FFI 补丁与版本锁定](../apple-iroh/README.md)。跨平台覆盖与缺口见[连接矩阵](results/product-matrix.md)。本地输出写入忽略的 `results/`，不要提交设备信息、网络地址或原始日志。

独立实验 workspace 固定在 iroh 1.4.1，详见 `versions.json`。它用于复现[早期互通实验](../../docs/archive/validation/connectivity/decision.md)。产品当前使用的版本见 [vendor](../../vendor/README.md)。

## 本地 Rust / Swift 基线

```sh
cargo build --manifest-path tools/connectivity-validation/Cargo.toml --locked
python3 tools/connectivity-validation/run.py --case lan --output /tmp/meerkat-results
python3 tools/connectivity-validation/run.py --case relay-only --output /tmp/meerkat-results
```

`lan` 在此 runner 中是 loopback 对照，不代表跨设备 LAN。`swift-direct` / `swift-relay` 使用 `/tmp/meerkat-swift-probe`，须先构建下面的扩展。echo 每块 64 KiB，校验逐字节顺序、SHA-256 和 TLS exporter；测试密钥只放忽略目录或临时目录。

## Swift 最小 FFI 扩展

官方 FFI 1.2.0 没有 exporter，[实验补丁](../apple-iroh/patches/iroh-ffi.patch) 转发原生连接现有 exporter API（输出长度 1–4096 字节），并增加 `disablePortMapping` 配置和 `CancellationHandle` / 三个 cancellable 方法。后续取消验证见 [记录](../../docs/archive/validation/connectivity/cancellation-fix.md)。Minimal preset 本身并不会禁用自动映射，探针现已显式关闭。补丁不是上游发行功能，不应把官方 XCFramework 与新生成的 binding 混用。

1. checkout `versions.json` 中的 FFI commit；在该 checkout 执行 `git apply --unidiff-zero <本仓库绝对路径>/tools/apple-iroh/patches/iroh-ffi.patch`。
2. `cargo build --locked --lib`。
3. `cargo run --locked --bin uniffi-bindgen -- generate --language swift --out-dir /tmp/meerkat-exporter-bindings --library target/debug/libiroh_ffi.dylib --config uniffi.toml`。
4. 复制生成的 `iroh_ffiFFI.modulemap` 为同目录 `module.modulemap`。
5. `IPHONEOS_DEPLOYMENT_TARGET=17.5 cargo build --locked --lib --target aarch64-apple-ios`。
6. macOS CLI 用生成的 `iroh_ffi.swift`、本目录 `swift/Probe.swift` / `swift/CLI.swift`，显式链接 `target/debug/libiroh_ffi.a`，链接 Network/SystemConfiguration/CoreWLAN。必须用静态库路径，不能仅写 `-liroh_ffi` 而误选开发目录 dylib。
7. iPhone 项目由 `swift/make_project.py` 生成；使用 `--swift-source`、`--headers`、`--library-dir` 指向上述同一构建，`--team` 由本机签名环境提供。`swift/build/TestIdentity.swift` 是忽略文件，包含测试 host 公钥和 iPhone 临时 Data 密钥，禁止提交。生成项目与真实设备安装需要本机 Xcode 签名环境。

探针将 Rust 返回的 exporter 与 Swift 同连接导出值比较，并验证不同 context 不同值。验证不代表 P-256 业务签名/配对/重放防护已经实现。

## 真机模式

- `--public-auto`：使用实验内固定的 TLS relay 地址及临时身份。
- `--direct ENDPOINT_ID IP:PORT`：不配置 relay 的公网直连对照。
- `--sustain`：同一连接、同一 stream 分块传输 16 MiB，每块停一秒；记录进度和路径，用于人工网络切换。
- `--qad`：显式使用测试 UDP 18443，当前 NAT 调查已暂停。
- `--debug-network`：启用上游调试日志；仅限临时测试身份。

`Documents/result.txt` 保存当前状态，`events.log` 保存进度。NWPathMonitor 是系统网络信息，必须结合 connection path、连续字节进度与人工操作时间轴；单一最终 PASS 不能证明完成过网络切换。长短测试关闭预算分别为 420/60 秒；超时关闭 endpoint，不能声称已经验证所有取消路径。

## Linux 隔离故障注入

只在明确授权的 Linux 测试机器以 root 运行：

```sh
python3 linux_fault.py /absolute/path/peer-probe udp-recovery
python3 linux_fault.py /absolute/path/peer-probe udp-loss
python3 linux_fault.py /absolute/path/peer-probe relay-restart
```

三个脚本文件 `linux_fault.py` / `fault_oracle.py` 和 binary 需位于可访问位置。每轮创建随机命名 netns，仅启用其 loopback；nft UDP 丢包规则完全位于该 namespace。finally 关闭子进程并删除 namespace，不改系统默认 namespace 防火墙。此项证明故障行为，不代表真实 WAN/NAT 成功率。

- recovery：初始丢 UDP，4 秒后解除，必须观察 relay → direct。
- loss：先 direct，4–24 秒丢 UDP，必须观察阻断期间 relay 上字节持续增长。恢复后保持 relay 不算数据失败，也不声称立即升级。
- restart：Host 禁用 IP transport，4 秒停止本轮 relay，8 秒重启；必须观察同一客户端进程/连接恢复与完整校验。

`fault_oracle.py` 独立判定场景，最终 echo PASS 与场景 PASS 分开。本轮增加 Windows、三浏览器大数据、30 分钟 loopback relay、身份拒绝和取消对照；仍有明确的取消失败与资源证明缺口，见上述 G0 矩阵。

## 本轮额外验证入口

- `cargo test --manifest-path tools/connectivity-validation/Cargo.toml --locked`：7 个正常测试；2 个历史取消路径失败诊断默认为 ignored。必须另跑 `--bin peer-probe -- --ignored --nocapture`，目前预期失败，不能仅凭默认绿色测试判定 GO。
- `python3 tools/connectivity-validation/soak.py`：30 分钟 loopback relay 校验；耗时不是可缩短的 sleep 占位。
- `windows.py --help`：Mac 驱动已授权 Windows OpenSSH 临时目录的双向矩阵；需要先同步源码并在 Windows `cargo build --locked`。脚本不修改防火墙；Windows Host UDP 入站需要部署者授权配置。本次临时规则已删除。
- `web/serve.py --help`：仅 loopback HTTPS 页面；临时 key 目录不在静态目录中；只允许本地 Host、同 Origin 配置请求，无访问日志。`tls-relay` 最后一个可选参数指定唯一允许的浏览器 Origin，例如 `https://localhost:18766`；native 无 Origin 仍需 allowlist。
- `uv run --with playwright python tools/connectivity-validation/web/check_browsers.py chrome --bulk-only`（或 `firefox`）：1 MiB 与 128 MiB，各三次。`--checks-only` 独立写结果，不覆盖 bulk 记录。运行前准备 server/relay 和测试身份。
- `web/check_safari.py`、`web/safari_lifecycle.py` 使用真实 Safari WebDriver session（临时 session 信息路径 `/tmp/meerkat-safari-session.json`）；不以 Playwright WebKit 替代 Safari。
- `web/lifecycle.py chrome|firefox`：实际 Origin/准入拒绝、页面关闭后重连及 Chrome CDP freeze。负向测试必须设置 `PROBE_RELAY_AUDIT_SSH` 与 `PROBE_RELAY_AUDIT_PATH`，读取已授权测试 relay 的结构化日志；每轮记录日志起点，并匹配之后的具体 EndpointId 与拒绝原因。客户端超时单独不算拒绝证据。没有完整 Rust task census 时明确记录未验收。
- `swift/CancellationProbe.swift`：与同套生成 binding 和 static library 编译，macOS CLI 参数为任一有效 EndpointId；iPhone App 用 `--cancel-auto`。只向本机 UDP sink 拨号，记录 `Task.cancel()` 的真实行为，FAIL 不表示网络连接问题。
- `swift/BindingFixture.swift`：验证公开 fixture 的 CryptoKit 兼容性；`make_project.py` 同时生成 iPhone fixture 源码。该静态向量与真实连接 exporter 检查是两项独立能力验证，不是正式认证协议。

原始大日志位于忽略的 `results/raw/`，可审阅脱敏摘要提交于 [docs/validation/connectivity/g0-evidence.json](../../docs/archive/validation/connectivity/g0-evidence.json)。本次只构建/运行实验 workspace，没有执行产品 workspace 全量测试或迁移产品。

显式取消的补丁是零上下文 patch，必须先 checkout `versions.json` 的精确 FFI commit，再使用 `git apply --unidiff-zero`。`swift/ExplicitCancellationProbe.swift` 可独立编译为 macOS CLI；iPhone 用 `--explicit-cancel-auto`。`--lifecycle-auto` 使用真实 scenePhase 事件做后台取消与前台重连。`--full-cancel-auto` 额外执行失败清理故障注入；macOS CLI 可在 EndpointId 后追加 `dial` / `write` / `background` 单独运行故障注入。旧 `--cancel-auto` 保留作为未接 handler 的失败对照，不因新扩展通过而删除。

### 生命周期、Release 包体与性能补充

见 [观测与限制](../../docs/archive/validation/connectivity/lifecycle-performance.md) 及 [结构化数据](../../docs/archive/validation/connectivity/lifecycle-performance.json)。本机 TLS relay 增加 `relay_open/relay_drop` connection-ID 账本，Host 增加 `resource_open/resource_drop` scope 记录；`PROBE_CA_FILE` 仅为这个实验 Host 显式指定测试 CA，不关闭原生 TLS 校验。

- `web/resource_probe.py chrome|firefox [--freeze-only]`：独立浏览器、真实传输后关闭/挂起；固定本机测试日志目录 `/tmp/meerkat-g0-resources`，不允许并发运行资源计数 case。
- `web/safari_resources.py [--close-only]`：使用新建 Safari WebDriver session（`/tmp/meerkat-safari-session.json`），默认冻结路径因缺少可信 page→PID 映射而拒绝运行，不发送进程信号；finally 关闭 session。`--close-only` 追加三轮真实标签关闭。
- `web/measure_browser.py chrome|firefox [rounds] [gc]`：Wasm memory 与独立浏览器进程 RSS 合计；Chrome 用 CDP 返回的实例 PID，Firefox 用唯一临时 profile 及子进程；追加 `gc` 做 idle 30 秒 + 显式 GC 的诊断对照。
- `web/measure_safari.py`：创建并删除真实 Safari session，记录 Wasm memory；导航 PID 差集的 RSS 归属已撤销，不再采用。
- iPhone 优化探针参数 `--performance-auto`：三轮 128 MiB 手机 loopback echo，记录进程 CPU 与采样 RSS；两端都在同一进程，不能代表蜂窝速度/能耗。
- `measure_size.py --probe APP --baseline APP --output JSON`：两份同设置 arm64 app 的字节增量和 Wasm/JS gzip 大小。baseline 为只含 SwiftUI 空壳的同配置临时 target；两者 Swift `-O`、dead strip，probe 链接 `cargo build --release --locked --target aarch64-apple-ios` 的静态库。

这些脚本只针对临时测试入口 `https://localhost:18766/`，relay 为 `https://localhost:18767/`；Chrome/Firefox/Safari 性能测试分别使用临时 key slot 1/3/2。资源测试必须串行；性能测试允许不同身份并行，但结果不用于跨浏览器性能排名。运行 Python 浏览器脚本用 `uv run --with playwright python ...`，不复用用户 browser profile。

## 目录整理与重新运行

重新运行前请构建探针、生成临时身份，并使用新的输出路径。早期实验的决策与脱敏摘要见[连接实验归档](../../docs/archive/validation/connectivity/README.md)。

## macOS ↔ Linux 真实产品矩阵

`cross_host.py` 驱动两台机器的真实 Host handlers、Rust Client 与同一认证连接上的 attachment streams。用 `--ssh-host`、`--mac-ip`、`--linux-ip` 指定已授权的测试机器。两端先准备一致的源码、现有根 `target/` 和离线依赖缓存，并备份远端已有修改。

下文命令中的 `SSH_HOST`、`MAC_IP` 和 `LINUX_IP` 由运行者设置并导出。报告在完成原始协议断言后，将设备、端点、Host 与连接标识替换为报告内代号。跨机运行参数中的 SSH 主机和网络地址在写出时也会替换。历史报告中的地址和用户路径已脱敏。

在仓库根目录构建 Mac 入口：

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$PWD/target" cargo build --offline --locked -p meerkat-host --features test-support --example peer-mobile-harness --example peer-cross-host-client
CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$PWD/target" cargo build --offline --locked -p meerkat-connectivity-server --bin meerkat-connectivity-server
```

Linux 只需在其根 `target/` 构建同一对 Host examples，使用 `--offline --locked`；不需要启动默认 Host 或安装服务。确认测试网络已允许对应入站流量后运行：

```sh
python3 tools/connectivity-validation/cross_host.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --linux-ip "$LINUX_IP" --repeats 3 --output tools/connectivity-validation/results/cross-host.json
```

四种组合各三次：Mac client→Linux Host / Linux client→Mac Host，分别为 direct 与私有 TLS relay。可用 `--directions`、`--paths` 选择单组；Linux direct Host 固定 UDP47616（`--linux-host-port`），Mac relay 为显式 LAN TCP19055，metrics 仅监听 loopback19056。runner 管理临时身份、私有 CA、0600邀请、Host/relay/SSH children、工作 deadline 与清理；它不修改系统信任、服务或防火墙。外部临时网络规则须由部署者授权并负责撤销。

每个 case 验证 pinned HostId/epoch/role、DESKTOP welcome、snapshot/projects/models READY、512000-byte photo cap、合法 PNG 原图下载/上传、hash/range/grant/FIN、取消后的控制可用及保存凭据的 SDK 重连。Relay 的空/损坏 allowlist 必须获得实际 typed native admission rejection 与 accepts=0；timeout 或 TLS 失败不算拒绝成功。逐阶段实际 path、配对认证耗时、应用 payload 字节和清理结果写入 JSON。该矩阵只证明 LAN 与私有 relay；物理断网、WAN/NAT 和 RSS/整机功耗不在其 PASS 声明内。

## Chrome / Firefox → Linux 真实产品 relay

`web/tests/browser_linux_product.py` 复用 browser Wasm/JS Client 与真实 Linux Host handler，正式 `meerkat-connectivity-server` wrapper 在 Mac LAN TCP19055、metrics 在 loopback19056；验证页仍只监听 loopback19052。远端只需已有一致源码与 `target/debug/examples/peer-mobile-harness`，Mac 另需已有 relay、peer-cross-host-client 与 `web/pkg` Wasm。它不执行源码同步或构建。

```sh
uv run --offline --with playwright python tools/connectivity-validation/web/tests/browser_linux_product.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --repeats 3 --output /tmp/meerkat-browser-linux-results
```

每个 browser 每次独立临时 profile/identity/Host/CA。Host 绑定 loopback，只给浏览器显式 relay；SSH 仅传私有 fixture/管理清理，业务不走 SSH tunnel。生产 wrapper 配置唯一允许的页面 Origin 与 EndpointId allowlist；空/损坏准入由 typed native 拒绝与 accepts0 检查。浏览器错误 Origin 只记录连接失败、accepts 未增加与另一个身份的允许 Origin 成功对照；没有精确 server reason，不声称单凭失败确定原因。

覆盖 DESKTOP owner/sole-reader、snapshot/projects/models READY、既有512000-byte图片上限、270388-byte合法PNG双向传输与65537-byte range、grant/hash/terminal/FIN、取消后control/sibling存活、4active/16waiters和freeze清理。每case300秒与整体deadline，远端配置在owned TMPDIR，0600邀请，验证PID/descendants退出后才删精确临时目录，relay accepts/disconnects清零差值；不宣称完整task census或RSS上限。本轮不重跑128MiB raw与超1MiB models source，原入口 `browser_product.py` 默认本地行为保留。浏览器仅在隔离测试profile接受私有CA，Linux显式CA且保留hostname验证；不改OS信任、服务或防火墙。结果边界见[产品矩阵](results/product-matrix.md)。

窄回归包含真实SSH提前失败/独立进程组子进程清理与默认本地fixture的browser启动失败路径：

```sh
MEERKAT_BROWSER_LINUX_TEST_SSH="$SSH_HOST" MEERKAT_BROWSER_LOCAL_SETUP_TEST=1 python3 -m unittest discover -s tools/connectivity-validation/web/tests -p 'test_*.py'
```

## macOS / Linux 实际产品故障验收

`cross_host_faults.py` 使用独立 `test-support` examples，复用真实 Host handlers 和 Rust SDK。两端先对齐源码与根 `target/`，仅构建这两个入口（Mac 另需上面的正式 relay wrapper 与用于导出公开 EndpointId 的 `peer-cross-host-client`）：

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$PWD/target" cargo build --offline --locked -p meerkat-host --features test-support --example peer-fault-host --example peer-fault-client
python3 tools/connectivity-validation/cross_host_faults.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --linux-ip "$LINUX_IP" --repeats 3 --output tools/connectivity-validation/results/cross-host-faults.json
```

Linux 复用缓存时使用 `CARGO_PROFILE_DEV_DEBUG=line-tables-only`；不执行广泛目录同步。默认目标为 Mac client→Linux relay、Linux client→Mac relay、Linux client→Mac LAN direct，各三次。每个 client 用同一个 Endpoint 并发连接跨机目标 Host 和 client 所在机器上的另一真实 Host；后者明确为 Direct，relay 组的 sibling 为 loopback，LAN 组为本机私有地址。上述默认故障组不含 Mac→Linux direct；它须显式选择，runner 不会创建防火墙规则。

Mac→Linux direct 故障组为 opt-in，不属于默认三组。仅在获授权的短窗口执行：

```sh
python3 tools/connectivity-validation/cross_host_faults.py \
  --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --linux-ip "$LINUX_IP" \
  --topologies mac-client-linux-direct --repeats 3 \
  --output tools/connectivity-validation/results/cross-host-faults-forward-direct.json
```

该运行使用 Mac `192.168.50.10` 到 Linux UDP `47651` 的临时 public-zone source `/32` 放行；runner 不管理防火墙。用户确认本轮 `900` 秒规则清理命令符合预期并已成功移除。

每case串联实际 owner 协议的 role 降级、保存凭据自动重认证与 typed forbidden；合法270388-byte PNG上传得到 Host 对65536-byte部分数据的ACK且未FIN时撤销，断开stream/control并校验未来auth的typed Unauthorized；真实 Host 进程替换复用临时持久配置/密钥，校验PID更换、同pin、新epoch、旧grant被SDK及新Host实际stream拒绝，恢复后做snapshot/图片hash。目标停机窗口内 sibling 必须用原connection完成实际control/资源。Relay组另停/重启正式wrapper进程，必须先观察旧QUIC实际closed事件与relay离线期间Direct sibling资源成功，才启动新PID并验SDK凭据恢复。请求timeout只能记录结果不确定，不能替代连接关闭；本组模拟较长relay中断，不代表瞬时无缝切换。

runner不触碰默认Host、系统服务、OS信任、防火墙或路由。Host/client lifetime有界，工作deadline先解除再清理；spawn所有者先登记再做fallible PID census，启动验证失败或PID/startTime不符即保留case并FAIL。完成每个子进程family验证后才删唯一临时目录。初测失败与修订前证据保留，最终范围/门禁见[产品矩阵](results/product-matrix.md)；不能从此组推导WAN/NAT、其他平台或完整G3通过。

```sh
PYTHONPATH=tools/connectivity-validation python3 -m unittest discover -s tools/connectivity-validation/tests
```

## Apple SDK 私有 TLS relay（F1）

先按 [Apple 静态包说明](../apple-iroh/README.md)生成固定版静态库和 Swift 绑定。然后在仓库根目录运行：

```sh
export CARGO_TARGET_DIR="$PWD/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --offline --locked -p meerkat-host --features test-support --example peer-mobile-harness
cargo build --offline --locked -p meerkat-connectivity-server
swift test --package-path ios/MeerkatKit --filter PeerRelayTrustInteropTests
python3 tools/connectivity-validation/apple_relay_trust.py
```

Swift 命令先编译测试。Python runner 准备隔离 Host、真实 relay 和三组 TLS 负例，再启用该测试。正例要求通过 relay 完成 MOBILE 配对、查询和重连。负例分别要求观察到未知 CA 或地址不匹配的 TLS 告警，且客户端不保存配对记录。临时根只交给专用 endpoint pool。默认 App 信任策略和系统信任不参与配置。[历史覆盖范围](results/product-matrix.md)

## Apple SDK on macOS → Linux MOBILE LAN direct

`apple_linux.py` 驱动生产 MeerkatKit `ConnectionController` / `PeerConnector` / MOBILE service 和隔离 Linux Host，测试运行在 macOS，不是 iPhone UI。目标为 `Direct(192.168.50.20:47616)`。该 runner 验证直连，私有 TLS relay 的验证见上方 F1。

这不是无前置的一键入口。先确认 SSH `tester@linux.example` 的 `~/meerkat` 源码副本与本地对应输入一致，Linux 根 `target/debug/examples/peer-mobile-harness` 由这批源码构建（`cargo build --offline --locked -p meerkat-host --features test-support --example peer-mobile-harness`，保留根 target 缓存）；不要用 Git HEAD 代替源 hash，远端允许没有 `.git`。Mac 需现有 pinned Apple FFI package/static library 和 Swift package 依赖。不要默认运行安装服务、默认 Host 或同步整个目录。

先确认 Linux harness 由同一份源码构建，再运行以下脚本比对两端源码并写入本地准备文件。源码或二进制变更后重新生成。

```sh
python3 - <<'PY'
import hashlib, json, os, pathlib, sys
sys.path.insert(0, 'tools/connectivity-validation')
import cross_host
root = pathlib.Path.cwd()
paths = cross_host.source_paths()

local = {p: hashlib.sha256((root / p).read_bytes()).hexdigest() for p in paths}
code = "import hashlib,json,pathlib,sys;r=pathlib.Path.home()/'meerkat';ps=json.load(sys.stdin);print(json.dumps({'sourceFiles':{p:hashlib.sha256((r/p).read_bytes()).hexdigest() for p in ps},'linuxMobileHarnessSHA256':hashlib.sha256((r/'target/debug/examples/peer-mobile-harness').read_bytes()).hexdigest()}))"
remote = json.loads(cross_host.ssh(os.environ['SSH_HOST'], ['python3', '-c', code], input=json.dumps(paths).encode()).stdout)
assert local == remote['sourceFiles'], 'local/remote source mismatch'
value = {'sourceInputsEqual': len(local), **remote}
output = root / 'tools/connectivity-validation/results/apple-linux-preflight.json'
output.parent.mkdir(parents=True, exist_ok=True)
cross_host.private_write(output, (json.dumps(value, indent=2) + '\n').encode())
PY
```

准备文件、构建 manifest 和结果均 exclusive-create；已有同名文件须先按证据归档，不能覆盖历史。先显式构建/冻结 Swift，然后再次校验源输入与 XCTest，最后才进入已获授权的网络窗口。Swift 复用 `ios/MeerkatKit/.build`，Cargo 只用根 target：

```sh
python3 tools/connectivity-validation/apple_linux.py --prepare-build --build-manifest /private/tmp/apple-linux-build.json
python3 tools/connectivity-validation/apple_linux.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --linux-ip "$LINUX_IP" --build-manifest /private/tmp/apple-linux-build.json --repeats 3 --output tools/connectivity-validation/results/apple-linux-direct.json
```

`--prepare-build` 冻结 Swift/test/package/FFI 输入、实际 XCTest binary 路径/hash；run 在启动远端前及每次执行前拒绝 stale 输入/binary，并用 `xcrun xctest` 加载同一冻结 bundle。编译与验收进程都按 owned session 的 PID/starttime 跟踪，stdout 有界排空，deadline 在 cleanup 前解除，失败保留 0600 私有日志与目录。Mac bind `.143`、Linux bind `.20:47616`；部署者须另行授权短时入站规则并确认撤销，runner 不管理规则。输出父目录须已存在，不能从仓库根写到不存在的裸 `results/`。

## Mac Rust SDK → Linux wrong Host business identity

`cross_host_wrong_peer.py` 是显式窄验收入口，复用既有严格 PID/startTime `Process` lifecycle 与正式私有 TLS relay wrapper。预先在 Mac 根 target 构建 `peer-cross-host-client`（`CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo build --offline --locked -p meerkat-host --features test-support --example peer-cross-host-client`）；Linux 使用已核对源码来源的既有 `peer-mobile-harness`，runner逐项比较577个未改Rust/Cargo/runtime输入，并单列Mac-only改变的client source/binary。比较失败即停止，不自动overlay/rebuild。需Mac现有`target/debug/meerkat-connectivity-server`、OpenSSL及已授权的私网SSH `tester@linux.example`；不操作默认Host/系统信任/防火墙/服务。

```sh
python3 tools/connectivity-validation/cross_host_wrong_peer.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --repeats 3 --output /private/tmp/meerkat-wrong-peer-new-run.json
```

使用新的output路径保留旧证据。Linux Host与Mac client均loopback UDP，业务仅经Mac正式wrapper私有TLS Relay，显式CA/hostname验证及Endpoint allowlist。独立合法签名wrong business binding绑定同一实际网络Endpoint，SDK必须返回exact identity `Unauthorized`，随后同邀请成功配对并跑完整既有正例控制/资源/reconnect；新模式不重跑invalid/reused邀请，也不输出其true字段。`beforePairProof`明确为SDK源码trace，非wire计数。默认client模式保持旧行为，本轮未重新执行默认四拓扑矩阵。失败保留私有case与日志，工作deadline在严格family cleanup前解除。

## Mac → Linux relay 容量边界

`cross_host_capacity.py` 复用已构建的 Linux `peer-mobile-harness`、Mac `peer-cross-host-client` 和正式 relay wrapper；Cargo 使用根 target。显式 `--capacity-checkpoint` 仅供此入口，默认 client 模式不变。runner配置私有TLS relay容量2，三个身份均在allowlist，真实SDK认证后暂停；第三probe必须typed拒绝且active仍2，再恢复原SDK完成真实业务，释放后同probe必须成功。它不修改OS规则或部署配置。

```sh
python3 tools/connectivity-validation/cross_host_capacity.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --repeats 3 --output tools/connectivity-validation/results/cross-host-capacity.json
```

输出目录的历史结果须先归档；运行前两端未改Host输入须匹配，已有fixture与Mac新client binary须对应当前源码。每case deadline在严格PID/starttime清理前解除，失败保留私有case，成功删除临时树。[历史覆盖范围](results/product-matrix.md)仅支持私有LAN容量限额/恢复，checkpoint暂停期间不声称持续业务流量，也不提升整体G3。

## 不完整 TLS 记录期间的跨机产品隔离

`cross_host_half_tls.py` 复用既有编译的 `--capacity-checkpoint` client 与 Linux Host，只新增 Python 工具，无 Rust rebuild。先按前面容量组准备 binary/source，再运行：

```sh
python3 tools/connectivity-validation/cross_host_half_tls.py --ssh-host "$SSH_HOST" --mac-ip "$MAC_IP" --repeats 3 --output tools/connectivity-validation/results/cross-host-half-tls.json
```

八个socket向同一私有relay listener发送不完整TLS record，getpeername及业务前后MSG_PEEK验证客户端pending窗口；原SDK期间完成真实控制/resources/reconnect，finally关闭精确socket并校验fresh TLS probe。仅有限隔离证据，不声明server握手task数/timeout/资源cap、慢读或生产压力。见[历史覆盖范围](results/product-matrix.md)与[矩阵](results/product-matrix.md)。
