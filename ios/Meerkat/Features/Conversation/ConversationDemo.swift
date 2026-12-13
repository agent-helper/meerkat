import Foundation
import MeerkatKit
import Observation

/// Explicitly local demo. No commands or approvals are sent to a real Host.
@MainActor @Observable
final class ConversationDemo: Identifiable {
    let id = UUID()
    var title: String
    let agent: String
    let workspace: String
    var timeline = ConversationTimeline()
    var draft = ""
    private(set) var running = false
    private var response: Task<Void, Never>?

    var pendingApproval: Bool {
        timeline.items.contains {
            if case let .tool(tool) = $0.content { return tool.state == .needsApproval }
            return false
        }
    }

    var status: String { pendingApproval ? "等待审批" : running ? "正在执行" : "可以继续" }

    init(title: String, agent: String, workspace: String, approval: Bool = false, empty: Bool = false) {
        self.title = title
        self.agent = agent
        self.workspace = workspace
        if empty { return }
        timeline.upsert(.init(content: .user("帮我检查扫码配对流程，补上错误提示。", [])))
        timeline.upsert(.init(content: .assistant("我会先查看配对状态和错误处理，再确认断线后的恢复逻辑。")))
        timeline.upsert(.init(content: .tool(.init(name: "Read", summary: "查看配对与连接实现",
            input: "Meerkat/Features/Pairing/PairingView.swift", workingDirectory: workspace,
            output: """
            演示读取摘要（非实际工具输出）：
            PairingView.swift
              扫描二维码
              校验配对内容
              展示配对进度
              提示二维码失效
            ConnectionController.swift
              尝试上次连接地址
              按配对记录尝试 Iroh 直连或中继
              验证 Host 身份和 EndpointId 绑定
              恢复已配对连接
              保留网络失败后的重试入口
            """, state: .succeeded))))
        timeline.upsert(.init(content: .assistant("## 配对流程\n扫码后的连接状态已经分开处理。建议保留这两种提示：\n\n- **二维码失效**：提示重新扫码。\n- **网络不可达**：保留配对信息，允许重试。\n\n错误文字应说明下一步操作，并保留用户已经输入的内容。")))
        if approval {
            timeline.upsert(.init(content: .tool(.init(name: "Bash", summary: "运行配对测试",
                input: "swift test --package-path MeerkatKit", workingDirectory: workspace,
                state: .needsApproval))))
            running = true
        }
    }

    func send() {
        guard ComposerAvailability(text: draft, connected: true, running: running).canSend else { return }
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        timeline.upsert(.init(content: .user(text, [])))
        draft = ""
        stream("这是本地 UI 演示，消息没有发送到主机。\n\n接入 Host 会话协议后，这里会逐步显示 agent 的真实回复，并保留工具调用和审批状态。\n\n```swift\n// 会话 UI 与 Host 事件适配层分离\nConversationView(session: session)\n```", completing: nil)
    }

    func decide(id: UUID, allow: Bool) {
        guard timeline.decideApproval(id: id, allow: allow) else { return }
        if allow {
            stream("演示测试已结束。真实接入时，是否执行成功以 Host 返回的工具结果为准。", completing: id)
        } else {
            running = false
            timeline.upsert(.init(content: .notice("演示：已拒绝此次工具调用，未执行命令。")))
        }
    }

    private func stream(_ text: String, completing toolID: UUID?) {
        response?.cancel()
        running = true
        response = Task { [weak self] in
            guard let self else { return }
            if let toolID, let row = timeline.items.first(where: { $0.id == toolID }), case var .tool(tool) = row.content {
                // Keep approval separate from execution, even in the demo.
                do { try await Task.sleep(for: .milliseconds(600)) } catch { return }
                tool.state = .running
                timeline.upsert(.init(id: toolID, content: .tool(tool)))
                do { try await Task.sleep(for: .milliseconds(600)) } catch { return }
                tool.state = .succeeded
                tool.output = "演示输出：配对测试通过。此命令未实际执行。"
                timeline.upsert(.init(id: toolID, content: .tool(tool)))
            }
            let id = UUID()
            var partial = ""
            for character in text {
                do { try await Task.sleep(for: .milliseconds(22)) } catch { return }
                partial.append(character)
                timeline.upsert(.init(id: id, content: .assistant(partial)))
            }
            running = false
            response = nil
        }
    }

    func stopStreaming() {
        if response != nil { stop() }
    }

    func stop() {
        guard running else { return }
        response?.cancel()
        response = nil
        running = false
        for row in timeline.items {
            if case var .tool(tool) = row.content,
               [.running, .needsApproval, .approved].contains(tool.state) {
                tool.state = .interrupted
                timeline.upsert(.init(id: row.id, content: .tool(tool)))
            }
        }
        timeline.upsert(.init(content: .notice("演示已停止。输入草稿已保留。")))
    }

    static func samples() -> [ConversationDemo] {
        [ConversationDemo(title: "完善扫码配对", agent: "Claude Code", workspace: "~/Projects/meerkat-ios", approval: true),
         ConversationDemo(title: "检查会话恢复逻辑", agent: "Codex", workspace: "~/Projects/meerkat-desktop")]
    }
}
