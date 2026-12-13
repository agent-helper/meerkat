import MeerkatKit
import SwiftUI
import UniformTypeIdentifiers

struct RelayTrustView: View {
    @Environment(ConnectionController.self) private var connection
    @Environment(\.openURL) private var openURL
    @State private var roots: [String: Data] = [:]
    @State private var pickingFile = false
    @State private var scanning = false
    @State private var camera: CameraAccess?
    @State private var pending: RelayTrustBundle?
    @State private var rejected: String?
    @State private var removal: String?
    @State private var notice: String?

    var body: some View {
        Form {
            if let bundle = pending {
                Section {
                    Text(bundle.origin).textSelection(.enabled)
                    fingerprint("新证书 SHA-256", bundle.certificate)
                    if let previous = roots[bundle.origin] {
                        fingerprint("现有证书 SHA-256", previous)
                    }
                    Button(roots[bundle.origin] == nil ? "信任此证书" : "替换信任的证书",
                           role: roots[bundle.origin] == nil ? nil : .destructive) {
                        perform {
                            try RelayTrustStore.shared.approve(bundle, replacing: roots[bundle.origin])
                            pending = nil
                            connection.relayTrustChanged(origin: bundle.origin)
                        }
                    }
                    Button("取消", role: .cancel) { pending = nil }
                } header: {
                    Text("核对中继证书")
                } footer: {
                    Text("请向管理员核对地址和指纹。此证书用于验证该地址的中继与托管连接服务。")
                }
            } else {
                Section {
                    Button { scanning = true } label: { Label("扫描信任二维码", systemImage: "qrcode.viewfinder") }
                    Button { pickingFile = true } label: { Label("导入信任文件", systemImage: "doc") }
                }
                if let notice { Section { Text(notice) } }
                if !roots.isEmpty {
                    Section("已信任的中继") {
                        ForEach(roots.keys.sorted(), id: \.self) { origin in
                            DisclosureGroup(origin) {
                                if let certificate = roots[origin] { fingerprint("SHA-256", certificate) }
                                Button("移除信任", role: .destructive) { removal = origin }
                            }
                        }
                    }
                }
            }
        }
        .navigationTitle("中继证书")
        .onAppear { perform {} }
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data]) { result in
            do {
                let url = try result.get()
                let granted = url.startAccessingSecurityScopedResource()
                defer { if granted { url.stopAccessingSecurityScopedResource() } }
                let file = try FileHandle(forReadingFrom: url)
                defer { try? file.close() }
                try review(file.read(upToCount: RelayTrustBundle.sizeLimit + 1) ?? Data())
            } catch let error as CocoaError where error.code == .userCancelled { }
            catch { rejected = "无法读取信任文件，请确认文件由连接服务导出。" }
        }
        .sheet(isPresented: $scanning) {
            NavigationStack {
                Group {
                    switch camera {
                    case nil: ProgressView()
                    case .granted:
                        QRScanner { value in
                            guard scanning else { return }
                            scanning = false
                            do { try review(Data(value.utf8)) }
                            catch { rejected = "无法识别信任二维码，请使用连接服务导出的二维码。" }
                        }
                    case .denied:
                        ContentUnavailableView {
                            Label("需要相机权限", systemImage: "camera")
                        } actions: {
                            Button("打开设置") { openURL(URL(string: UIApplication.openSettingsURLString)!) }
                        }
                    case .unsupported:
                        ContentUnavailableView("这台设备不支持扫码", systemImage: "qrcode.viewfinder")
                    }
                }
                .navigationTitle("扫描中继信任二维码")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("取消") { scanning = false } } }
            }.task { camera = await CameraAccess.request() }
        }
        .alert("中继证书", isPresented: Binding(get: { rejected != nil }, set: { if !$0 { rejected = nil } })) {
            Button("好", role: .cancel) {}
        } message: { Text(rejected ?? "") }
        .alert("移除中继证书？", isPresented: Binding(get: { removal != nil }, set: { if !$0 { removal = nil } }),
               presenting: removal) { origin in
            Button("移除信任", role: .destructive) {
                perform {
                    if let previous = roots[origin] {
                        try RelayTrustStore.shared.remove(origin: origin, expected: previous)
                        connection.relayTrustChanged(origin: origin)
                    }
                }
            }
            Button("取消", role: .cancel) {}
        } message: { origin in Text(origin) }
    }

    private func review(_ data: Data) throws {
        let bundle = try RelayTrustBundle(data: data)
        roots = try RelayTrustStore.shared.certificates()
        if roots[bundle.origin] == bundle.certificate {
            notice = "已信任 \(bundle.origin) 的此份证书。"
        } else {
            notice = nil
            pending = bundle
        }
    }

    private func perform(_ operation: () throws -> Void) {
        do {
            try operation()
            roots = try RelayTrustStore.shared.certificates()
        } catch {
            pending = nil
            rejected = "无法更新中继证书。最多可保存 32 个中继，请重新打开并核对。"
        }
    }

    private func fingerprint(_ title: String, _ data: Data) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(RelayTrustBundle.fingerprint(data)).font(.footnote.monospaced()).textSelection(.enabled)
        }
    }
}
