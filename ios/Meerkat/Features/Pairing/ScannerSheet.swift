import AVFoundation
import MeerkatKit
import SwiftUI
import VisionKit

/// Scans the computer's pairing QR code. Hands over the first valid link and
/// nothing after it; the code itself is never logged.
struct ScannerSheet: View {
    let endpointID: String?
    let onLink: (PeerPairingLink) -> Void

    init(endpointID: String? = nil, onLink: @escaping (PeerPairingLink) -> Void) { self.endpointID = endpointID; self.onLink = onLink }

    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var access: CameraAccess?
    @State private var hint: String?
    @State private var delivered = false

    #if DEBUG
    #if targetEnvironment(simulator)
    @State private var enteringLink = true
    #else
    @State private var enteringLink = false
    #endif
    @State private var linkDraft = ""
    @State private var linkError: String?
    #endif

    var body: some View {
        NavigationStack {
            pairingContent
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(InterfaceStyle.background)
                .buttonStyle(ActionButtonStyle())
                .safeAreaInset(edge: .bottom) {
                    if let endpointID {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("专用中继需先授权此设备 EndpointId").font(.footnote).foregroundStyle(.secondary)
                            HStack {
                                Text(endpointID).font(.caption.monospaced()).lineLimit(2).textSelection(.enabled)
                                Button("拷贝") { UIPasteboard.general.string = endpointID }
                            }
                        }.padding().frame(maxWidth: .infinity).background(.regularMaterial)
                    }
                }
                .navigationTitle(navigationTitle)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    #if DEBUG
                    ToolbarItem(placement: .primaryAction) {
                        Button(enteringLink ? "扫描二维码" : "输入链接") {
                            enteringLink.toggle()
                        }
                    }
                    #endif
                    ToolbarItem(placement: .cancellationAction) {
                        Button("取消") { dismiss() }
                    }
                }
        }
        .task(id: requestsCamera) {
            guard requestsCamera else { return }
            access = await CameraAccess.request()
        }
        .task(id: hint) {
            guard hint != nil else { return }
            try? await Task.sleep(for: .seconds(2))
            hint = nil
        }
    }

    private var requestsCamera: Bool {
        #if DEBUG
        !enteringLink
        #else
        true
        #endif
    }

    private var navigationTitle: String {
        requestsCamera ? "扫描配对二维码" : "Debug 配对"
    }

    @ViewBuilder
    private var pairingContent: some View {
        #if DEBUG
        if enteringLink { debugLinkForm }
        else { content }
        #else
        content
        #endif
    }

    #if DEBUG
    private var debugLinkForm: some View {
        Form {
            Section {
                TextField("meerkat://pair#…", text: $linkDraft, axis: .vertical)
                    .lineLimit(3...8)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .privacySensitive()
                    .accessibilityLabel("配对链接")
            } header: {
                Text("配对链接")
            } footer: {
                Text("粘贴主机生成的完整配对链接。链接过期后，请在主机重新生成。")
            }
            Section {
                if let linkError {
                    Text(linkError).foregroundStyle(.red)
                }
                Button("配对") { submitDebugLink() }
                    .disabled(linkDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || delivered)
            }
        }
        .buttonStyle(.automatic)
        .onChange(of: linkDraft) { _, _ in linkError = nil }
    }

    private func submitDebugLink() {
        guard !delivered else { return }
        do {
            let link = try PeerPairingLink.parse(linkDraft.trimmingCharacters(in: .whitespacesAndNewlines))
            delivered = true
            linkDraft = ""
            onLink(link)
        } catch {
            linkError = "无法识别配对链接，请粘贴完整的 meerkat://pair#… 链接。"
        }
    }
    #endif

    @ViewBuilder
    private var content: some View {
        switch access {
        case nil:
            ProgressView()
        case .denied:
            ContentUnavailableView {
                Label("需要相机权限", systemImage: "camera")
            } description: {
                Text("Meerkat 需要相机权限来扫描主机上的配对二维码。")
            } actions: {
                Button("打开设置") { openURL(URL(string: UIApplication.openSettingsURLString)!) }
            }
        case .unsupported:
            ContentUnavailableView("这台设备不支持扫码", systemImage: "qrcode.viewfinder")
        case .granted:
            QRScanner(onPayload: handle)
                .ignoresSafeArea(edges: .bottom)
                .overlay(alignment: .top) {
                    VStack(spacing: 8) {
                        Label("对准主机上的二维码", systemImage: "qrcode.viewfinder")
                            .font(.headline)
                        Text("Meerkat 设置 → 远程控制 → 配对远程设备")
                            .font(.subheadline)
                    }
                    .multilineTextAlignment(.center)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                    .modifier(FloatingGlassSurface(shape: RoundedRectangle(cornerRadius: 20)))
                    .padding(20)
                    .allowsHitTesting(false)
                }
                .overlay(alignment: .bottom) {
                    Text(hint ?? "识别二维码后将自动配对")
                        .font(.subheadline.weight(.medium))
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 20)
                        .padding(.vertical, 14)
                        .modifier(FloatingGlassSurface(shape: RoundedRectangle(cornerRadius: 18)))
                        .padding(.horizontal, 24)
                        .padding(.bottom, 40)
                        .allowsHitTesting(false)
                }
        }
    }

    private func handle(_ payload: String) {
        guard !delivered else { return }
        do {
            let link = try PeerPairingLink.parse(payload)
            delivered = true
            Log.pairing.info("Scanned a pairing code")
            onLink(link)
        } catch PairingLinkError.malformed {
            hint = "无法识别这个配对码，请重新扫码"
        } catch {
            hint = "不是 Meerkat 配对码"
        }
    }
}

enum CameraAccess {
    case granted
    case denied
    case unsupported

    @MainActor
    static func request() async -> CameraAccess {
        guard DataScannerViewController.isSupported else { return .unsupported }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: return .granted
        case .notDetermined: return await AVCaptureDevice.requestAccess(for: .video) ? .granted : .denied
        default: return .denied
        }
    }
}

struct QRScanner: UIViewControllerRepresentable {
    let onPayload: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])],
                                                recognizesMultipleItems: false, isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {
        context.coordinator.onPayload = onPayload
        if !scanner.isScanning {
            do {
                try scanner.startScanning()
            } catch {
                Log.pairing.error("Couldn't start scanning: \(String(describing: error), privacy: .public)")
            }
        }
    }

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(onPayload: onPayload)
    }

    @MainActor
    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        var onPayload: (String) -> Void

        init(onPayload: @escaping (String) -> Void) {
            self.onPayload = onPayload
        }

        func dataScanner(_ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            for case let .barcode(barcode) in addedItems {
                if let payload = barcode.payloadStringValue { onPayload(payload) }
            }
        }
    }
}
