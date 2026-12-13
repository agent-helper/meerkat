import Foundation

public enum BridgeFailure: Error, LocalizedError, Equatable {
    case disconnected, timedOut, host(String)
    public var errorDescription: String? {
        switch self {
        case .disconnected: "与主机的连接已断开"
        case .timedOut: "主机未及时响应；请确认 Host 已升级并启用 Bridge"
        case let .host(code): Self.explanation(of: code) ?? "Host 无法读取会话（\(code)）"
        }
    }

    /// What a Host code means for the user; nil for a code this build does not know.
    static func explanation(of code: String) -> String? {
        switch code {
        case "github_busy": "主机正在读取其他 GitHub 请求，请稍后刷新"
        case "resource_limit": "传输缓冲区已满，请稍后重试"
        case "invalid_image", "invalid_attachment": "照片无法读取，请重新选择"
        case "attachment_checksum": "照片校验失败，请重新上传"
        case "attachment_incomplete": "照片尚未上传完成，请重试"
        case "attachment_not_found": "照片已过期、已移除，或由其他设备上传"
        case "attachment_capacity": "主机的照片暂存空间已满，请稍后重试"
        case "attachments_too_large": "照片总大小超过限制，请减少照片数量"
        case "too_many_attachments": "每条消息最多发送 4 张照片"
        case "duplicate_attachment": "同一条消息不能重复附加同一照片"
        case "host_restarted": "主机已重启，本次发送结果未知；请先核对主机上的会话记录"
        case "session_running": "当前正在执行，可将消息排入下一轮"
        case "resume_required": "先发送一条消息继续此会话，才能进行此操作"
        case "session_connecting": "正在连接会话，请稍后再发送"
        case "external_control_unsupported": "此外部会话没有可用控制通道，请在主机上操作"
        case "pending_approval": "请先处理待审批请求"
        case "stale_pending": "此请求已处理或已过期，请刷新状态"
        case "pending_content_truncated": "请先查看完整审批内容，再允许此操作"
        case "pending_detail_too_large": "审批全文过大，请在主机查看和批准；手机仍可拒绝"
        case "review_capacity": "主机正在处理较多审批，请稍后重新加载全文或在主机上处理"
        case "stale_review": "审批全文已变化或已过期，请重新加载后确认"
        case "invalid_offset": "内容读取或上传中断，请重新加载"
        case "provider_pending_unavailable": "Provider 未提供待处理内容，请在主机上处理"
        case "question_answer_unsupported": "手机暂不支持回答此问题，请在主机上处理"
        case "not_a_question": "这项请求不是问题，请刷新状态"
        case "no_pending_question": "当前没有待回答的问题"
        case "operation_unsupported": "此请求不支持这项操作，请刷新状态"
        case "queue_full": "队列已满（最多 8 条），请等待或删除排队消息"
        case "queue_item_not_pending": "此消息已发送或取消，请刷新记录"
        case "message_capacity": "Host 的消息记录已满，未接受本次输入"
        case "message_not_found": "Host 未找到此消息结果，请核对主机记录"
        case "provider_execution_failed": "Provider 执行失败，请查看主机上的详细错误"
        case "provider_unavailable": "Provider 暂不可用，请检查主机配置"
        case "control_unavailable": "当前停止通道不可用，请在主机上处理"
        case "not_running": "当前没有正在执行的任务"
        case "environment_pending": "主机正在准备运行环境，请稍后重试"
        case "no_pending_approval": "当前没有待审批请求"
        case "invalid_response": "Host 返回的状态无法解析，请核对上次操作结果"
        case "not_a_git_repository": "这个项目不在 git 仓库里，不能用 worktree。"
        case "worktree_failed": "无法创建 worktree。"
        case "project_unavailable": "项目已不可用，请重新选择项目"
        case "session_busy": "会话正在执行，或主机上有未发送的草稿，请稍后再试"
        case "read_only": "此会话暂不支持从手机发送，请在主机上继续"
        case "send_failed": "消息未能发送，请检查主机上的 agent 状态后重试"
        case "invalid_input": "请输入消息（最多 16,000 字节）并选择项目"
        case "control_timeout": "主机未及时确认，重试将核对本次发送结果"
        case "id_conflict": "发送请求已改变，请关闭编辑页后重试"
        case "unsupported": "当前 Host 不支持此会话接口，请更新桌面端"
        case "updates_unsupported": "主机尚未支持实时订阅，请更新 desktop 后重试"
        case "updates_timeout": "实时订阅未获得确认，请检查 desktop 和网络后重试"
        case "subscription_capacity": "主机的实时订阅数量已满，请关闭其他会话后重试"
        case "read_failed", "unavailable": "暂时无法读取此会话的历史，请稍后重试"
        case "read_timeout", "busy": "主机正在读取会话，请稍后重试"
        case "not_found", "session_not_found": "此会话已不在 Host 中，请返回刷新列表"
        case "fork_point_unavailable": "已无法从这条回复分叉，请刷新会话后重试"
        case "fork_unavailable": "此会话还没有可分叉的记录"
        case "history_unavailable": "主机读不到此会话的已保存记录，暂时无法分叉"
        case "offline": "会话 runtime 已离线，暂时无法读取历史"
        case "policy_disallowed": "组织策略不允许这种审批方式"
        case "config_unknown": "这次运行还不知道 config.toml 的设置；请在发送前或新会话里选择"
        case "permission_refused": "Agent 未接受这种审批方式"
        case "models_loading": "主机还在读取模型列表，请稍后再选"
        case "model_refused": "Agent 未接受这个模型"
        case "effort_refused": "Agent 未接受这档推理强度"
        case "directory_missing": "会话的工作目录已不存在；如需继续，请在现有项目中新建会话"
        case "directory_root": "Agent 不能在根目录中运行；如需继续，请在现有项目中新建会话"
        case "agent_unavailable": "Agent 当前无法接收指令"
        case "agent_exited": "Agent 进程已退出"
        case "daemon_lost": "与 Codex 后台服务的连接已断开"
        case "agent_error": "Agent 报错"
        case "join_failed": "无法通过 Codex 后台服务加入这个会话"
        default: nil
        }
    }
}

/// A request to the Host and its result, as stores make them through `BridgeClient.send`.
typealias BridgeSendHandler = @MainActor (Meerkat_V1_Request.OneOf_Kind) async throws -> Meerkat_V1_Reply.OneOf_Result

/// Shares ConnectionController's sole reader. Requests never receive from the socket.
@MainActor
public final class BridgeClient {
    private var transport: Transport?
    struct PeerContext: Equatable { let hostID: String; let epoch: String; let generation: Int }
    private var peerContext: PeerContext?
    private var resources: PeerResources?
    private var githubBudgets: [String: (epoch: String, state: GithubBudgetState)] = [:]
    private var resourceFailure = false
    private var pendingResources: [String: CheckedContinuation<PeerResourceReply, Error>] = [:]
    private var resourceTimeouts: [String: Task<Void, Never>] = [:]

    private var pending: [String: CheckedContinuation<ReplyResult, Error>] = [:]
    private var timeouts: [String: Task<Void, Never>] = [:]
    private var updates: [String: AsyncThrowingStream<Void, Error>.Continuation] = [:]
    private let now: () -> Date
    /// The Host's clock minus this one's, from recent replies. Each reads low by how long its
    /// reply took to arrive.
    private var clockSamples: [TimeInterval] = []
    /// How far the Host's clock is ahead of this one: the largest recent sample, the one
    /// delayed least, so a slow reply can't step a running count back. Nil until the first reply.
    public var hostClockOffset: TimeInterval? { clockSamples.max() }

    public init(now: @escaping () -> Date = Date.init) { self.now = now }
    func connect(_ transport: Transport, peer: PeerContext? = nil) {
        disconnect(); self.transport = transport; self.peerContext = peer
        if let peer, githubBudgets[peer.hostID]?.epoch != peer.epoch {
            githubBudgets[peer.hostID] = (peer.epoch, GithubBudgetState(now: now))
        }
        if let peer, let transport = transport as? PeerTransport, transport.resourceStreams > 0 {
            do { resources = try PeerResources(bridge: self, transport: transport, context: peer, maxStreams: transport.resourceStreams) }
            catch { resourceFailure = true }
        }
    }
    func disconnect() {
        resources?.close(); resources = nil; resourceFailure = false
        transport = nil; peerContext = nil
        for id in Array(pendingResources.keys) { finishResource(id, .failure(BridgeFailure.disconnected)) }
        for id in Array(pending.keys) { finish(id, .failure(BridgeFailure.disconnected)) }
        let active = updates.values
        updates.removeAll()
        for continuation in active { continuation.finish(throwing: BridgeFailure.disconnected) }
    }
    func uploadPhoto(_ photo: DraftPhoto, epoch: String) async throws -> PhotoAttachment? {
        guard !resourceFailure else { throw BridgeFailure.host("resource_limit") }
        guard let resources else { return nil }
        return try await resources.upload(photo, epoch: epoch)
    }
    func downloadImage(_ image: ConversationImage, variant: ConversationImageVariant) async throws -> Data? {
        guard variant == .original else { return nil }
        guard !resourceFailure else { throw BridgeFailure.host("resource_limit") }
        guard let resources else { return nil }
        return try await resources.download(image)
    }
    /// Only the controller's existing control reader invokes this demultiplexer.
    @discardableResult
    func receiveResource(_ reply: Meerkat_V1_DesktopReply, generation: Int, lease: PeerBufferBudget.Lease? = nil) -> Bool {
        guard let peerContext, generation == peerContext.generation,
              reply.hasIdentity, reply.identity.hostID == peerContext.hostID,
              reply.identity.epoch == peerContext.epoch, pendingResources[reply.id] != nil else { return false }
        switch reply.result {
        case let .failure(failure) where failure.code == "github_read_failed" && !failure.message.isEmpty:
            finishResource(reply.id, .failure(GithubReadError(message: String(failure.message.prefix(1024)))))
        case let .failure(failure): finishResource(reply.id, .failure(BridgeFailure.host(failure.code)))
        case .resourcePrepared, .attachmentUpload, .workspace: finishResource(reply.id, .success(PeerResourceReply(reply: reply, lease: lease)))
        default: finishResource(reply.id, .failure(BridgeFailure.host("invalid_response")))
        }
        return true
    }
    func prepareResource(_ request: Meerkat_V1_DesktopPrepareTransfer, requestID: String = UUID().uuidString,
                         timeout: Duration = .seconds(20), context expected: PeerContext? = nil) async throws -> PeerResourceReply {
        guard let context = peerContext, expected == nil || expected == context else { throw BridgeFailure.disconnected }
        var operation = Meerkat_V1_DesktopResourceTransfer(); operation.prepare = request
        return try await sendPeerRequest(.resource(id: requestID, epoch: context.epoch, operation: PeerResourceOperation(wire: operation)),
                                         id: requestID, context: context, timeout: timeout, cancelTransfer: request.transferID)
    }

    public func githubBudgetState(host: String) -> GithubBudgetState? {
        guard peerContext?.hostID == host else { return nil }
        return githubBudgets[host]?.state
    }

    public func refreshGithubBudget(host: String, force: Bool = false) async {
        guard let context = peerContext, let state = githubBudgetState(host: host) else { return }
        // A request belongs to the Host cache and may finish after the sheet closes.
        await Task {
            guard peerContext == context else { return }
            await state.load(force: force) { try await self.githubBudget(host: host) }
        }.value
    }

    func githubRead(_ operation: GithubRead, host: String) async throws -> Meerkat_V1_DesktopWorkspaceReply {
        guard let context = peerContext, context.hostID == host else { throw BridgeFailure.disconnected }
        let id = UUID().uuidString
        let reply = try await sendPeerRequest(.github(id: id, epoch: context.epoch, operation: operation),
                                              id: id, context: context, timeout: .seconds(45))
        guard case var .workspace(workspace) = reply.reply.result else { throw BridgeFailure.host("invalid_response") }
        if case var .githubRepo(repo) = workspace.result, !repo.iconPng.isEmpty {
            guard repo.iconPng.count <= 512 * 1024 else { throw BridgeFailure.host("resource_limit") }
            repo.iconPng = try PeerBufferBudget.shared.copy(repo.iconPng, bulk: false)
            workspace.githubRepo = repo
        }
        return workspace
    }

    private func sendPeerRequest(_ message: ClientMessage, id requestID: String, context: PeerContext,
                                 timeout: Duration, cancelTransfer: String? = nil) async throws -> PeerResourceReply {
        try Task.checkCancellation()
        guard let transport, peerContext == context else { throw BridgeFailure.disconnected }
        guard pendingResources.count < 32, pendingResources[requestID] == nil else { throw BridgeFailure.host("resource_limit") }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                pendingResources[requestID] = continuation
                resourceTimeouts[requestID] = Task { [weak self] in
                    do { try await Task.sleep(for: timeout); self?.finishResource(requestID, .failure(BridgeFailure.timedOut)) } catch {}
                }
                Task { [weak self] in
                    guard self?.pendingResources[requestID] != nil, self?.peerContext == context else { return }
                    do { try await transport.sendMessage(message) }
                    catch { self?.finishResource(requestID, .failure(error)) }
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in
                self?.finishResource(requestID, .failure(CancellationError()))
                if let cancelTransfer { self?.cancelResource(cancelTransfer, context: context) }
            }
        }
    }
    func cancelResource(_ transferID: String) { if let peerContext { cancelResource(transferID, context: peerContext) } }
    func cancelResource(_ transferID: String, context: PeerContext) {
        guard peerContext == context, let transport else { return }
        var operation = Meerkat_V1_DesktopResourceTransfer(); operation.cancel.transferID = transferID
        Task { try? await transport.sendMessage(.resource(id: UUID().uuidString, epoch: context.epoch, operation: PeerResourceOperation(wire: operation))) }
    }
    private func finishResource(_ id: String, _ result: Result<PeerResourceReply, Error>) {
        resourceTimeouts.removeValue(forKey: id)?.cancel()
        pendingResources.removeValue(forKey: id)?.resume(with: result)
    }

    /// Kept across reconnects, so a page back from the background shows durations at once;
    /// another computer has its own clock.
    func forgetHostClock() { clockSamples.removeAll() }
    /// A reply from the computer. An error fails its request.
    func receive(id: String, result: ReplyResult, hostNow: Date? = nil, lease: PeerBufferBudget.Lease? = nil) {
        var result = result
        if case var .typed(typed) = result { typed.lease = lease; result = .typed(typed) }
        if let hostNow { clockSamples = (clockSamples + [hostNow.timeIntervalSince(now())]).suffix(16) }
        let outcome: Result<ReplyResult, BridgeFailure> = if case let .error(code) = result { .failure(.host(code)) } else { .success(result) }
        if pending[id] == nil, case let .failure(error) = outcome {
            updates[id]?.finish(throwing: error)
            return
        }
        finish(id, outcome.mapError { $0 })
    }
    func unsupported() {
        for id in Array(pending.keys) { finish(id, .failure(BridgeFailure.host("unsupported"))) }
    }

    func receiveUpdate(id: String) { updates[id]?.yield(()) }

    /// Subscribe before reading, then coalesce changes arriving during a read into
    /// one pending refresh. The caller's page task owns the subscription lifetime.
    public func observeUpdates(scope: UpdateScope, timeout: Duration = .seconds(8), refresh: @MainActor () async -> Void) async throws {
        try Task.checkCancellation()
        guard let subscribedTransport = transport else { throw BridgeFailure.disconnected }
        let id = UUID().uuidString
        let (stream, continuation) = AsyncThrowingStream<Void, Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        updates[id] = continuation
        defer {
            updates.removeValue(forKey: id)?.finish()
            if transport === subscribedTransport {
                Task { try? await subscribedTransport.sendMessage(.updatesUnsubscribe(id: id)) }
            }
        }
        let reply: ReplyResult
        do {
            reply = try await sendRequest(.updatesSubscribe(id: id, scope: scope), id: id, timeout: timeout)
        } catch BridgeFailure.host("unsupported") {
            throw BridgeFailure.host("updates_unsupported")
        } catch BridgeFailure.timedOut {
            throw BridgeFailure.host("updates_timeout")
        }
        guard case .subscribed(updatesVersion: 1) = reply else { throw BridgeFailure.host("updates_unsupported") }
        continuation.yield(())
        for try await _ in stream {
            try Task.checkCancellation()
            guard transport === subscribedTransport else { throw BridgeFailure.disconnected }
            await refresh()
        }
        try Task.checkCancellation()
    }

    /// A catalog or control request. A refusal throws ``BridgeFailure/host(_:)`` with its code.
    func send(_ kind: Meerkat_V1_Request.OneOf_Kind, timeout: Duration = .seconds(60)) async throws -> Meerkat_V1_Reply.OneOf_Result {
        let id = UUID().uuidString
        guard case let .typed(typed) = try await sendRequest(.request(id: id, kind: TypedRequest(kind: kind)), id: id, timeout: timeout) else {
            throw BridgeFailure.host("invalid_response")
        }
        // The only arbitrary-length mobile Reply bytes field is ImageResult.data.
        // Detach it into an independently charged owner before the decode lease ends.
        if typed.lease != nil, case var .catalog(catalog) = typed.result, case var .image(image) = catalog.kind {
            image.data = try PeerBufferBudget.shared.copy(image.data, bulk: false)
            catalog.kind = .image(image)
            return .catalog(catalog)
        }
        return typed.result
    }

    private func sendRequest(_ message: ClientMessage, id: String, timeout: Duration) async throws -> ReplyResult {
        try Task.checkCancellation()
        guard let transport else { throw BridgeFailure.disconnected }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                pending[id] = continuation
                timeouts[id] = Task { [weak self] in
                    do {
                        try await Task.sleep(for: timeout)
                        self?.finish(id, .failure(BridgeFailure.timedOut))
                    } catch {}
                }
                Task { [weak self] in
                    guard self?.pending[id] != nil else { return }
                    do {
                        try await transport.sendMessage(message) }
                    catch { self?.finish(id, .failure(error)) }
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.finish(id, .failure(CancellationError())) }
        }
    }
    private func finish(_ id: String, _ result: Result<ReplyResult, Error>) {
        timeouts.removeValue(forKey: id)?.cancel()
        pending.removeValue(forKey: id)?.resume(with: result)
    }
}
