import AVFoundation
import CoreImage
import SwiftUI

/// What the shutter hands back at once: where the viewfinder was, and the photo, shown as the
/// frame on screen until it arrives processed.
struct CameraShot {
    /// The viewfinder, in the window.
    let area: CGRect
    let photo: PhotoOriginal
}

/// The camera behind the composer's "拍照": the shutter takes one photo and uses it, unasked.
/// The screen stays portrait however the phone is held; the photo keeps the way it was taken.
struct CameraView: View {
    let onClose: () -> Void
    let onShot: (CameraShot) -> Void
    @State private var camera = CameraCapture()
    @State private var area = CGRect.zero
    @State private var focus: CGPoint?
    @State private var zooming = false
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(spacing: 0) {
            topBar
            Spacer(minLength: 0)
            viewfinder
            Spacer(minLength: 0)
            bottomBar
        }
        .background(Color.black.ignoresSafeArea())
        // Dark inside SwiftUI only: overriding the controller's style also darkened the keyboard
        // that comes back once the camera closes.
        .environment(\.colorScheme, .dark)
        .task { await camera.start() }
        .onDisappear { camera.stop() }
        .task(id: focus) {
            guard focus != nil else { return }
            try? await Task.sleep(for: .seconds(1.2))
            withAnimation { focus = nil }
        }
    }

    private var topBar: some View {
        HStack {
            Button(action: onClose) { Image(systemName: "xmark") }
                .accessibilityLabel("关闭")
            Spacer()
            if camera.flashAvailable {
                Button { camera.cycleFlash() } label: { Image(systemName: flashSymbol) }
                    .accessibilityLabel("闪光灯")
                    .accessibilityValue(flashTitle)
            }
        }
        .buttonStyle(CameraIconStyle())
        .padding(.horizontal, 16).padding(.vertical, 8)
    }

    @ViewBuilder private var viewfinder: some View {
        switch camera.status {
        case .denied:
            ContentUnavailableView {
                Label("需要相机权限", systemImage: "camera")
            } description: {
                Text("在设置中允许 Meerkat 使用相机后即可拍照。")
            } actions: {
                Button("打开设置") { openURL(URL(string: UIApplication.openSettingsURLString)!) }
            }
        case .unavailable:
            ContentUnavailableView("相机不可用", systemImage: "camera", description: Text("请关闭后重试。"))
        case .starting, .running:
            CameraPreview(camera: camera, onFocus: { point in
                withAnimation(.easeOut(duration: 0.15)) { focus = point }
            }, onZoom: { active in
                if active { zooming = true } else {
                    Task {
                        try? await Task.sleep(for: .seconds(1))
                        withAnimation { zooming = false }
                    }
                }
            })
            .aspectRatio(3 / 4, contentMode: .fit)
            .clipped()
            .background {
                GeometryReader { geometry in
                    Color.clear
                        .onAppear { area = geometry.frame(in: .global) }
                        .onChange(of: geometry.frame(in: .global)) { _, frame in area = frame }
                }
            }
            .overlay {
                if let focus {
                    RoundedRectangle(cornerRadius: 4).stroke(.yellow, lineWidth: 1.5)
                        .frame(width: 72, height: 72)
                        .position(focus)
                        .allowsHitTesting(false)
                        .transition(.scale(scale: 1.3).combined(with: .opacity))
                }
            }
            .overlay(alignment: .bottom) {
                if zooming {
                    Text(zoomTitle)
                        .font(.footnote.weight(.semibold)).monospacedDigit()
                        .padding(.horizontal, 12).frame(minHeight: 32)
                        .modifier(FloatingGlassSurface(shape: Capsule()))
                        .padding(.bottom, 12)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
        }
    }

    @ViewBuilder private var bottomBar: some View {
        HStack {
            if camera.status == .starting || camera.status == .running {
                Color.clear.frame(width: 44, height: 44)
                Spacer()
                Button {
                    camera.capture { frame, read in onShot(CameraShot(area: area, photo: PhotoOriginal(preview: frame, read: read))) }
                } label: { Color.clear }
                    .buttonStyle(ShutterStyle())
                    .disabled(camera.status != .running || camera.capturing)
                    .accessibilityLabel("拍照")
                Spacer()
                Button { camera.flip() } label: { Image(systemName: "arrow.triangle.2.circlepath.camera") }
                    .buttonStyle(CameraIconStyle())
                    .disabled(camera.status != .running || camera.capturing)
                    .accessibilityLabel("切换前后摄像头")
            }
        }
        .frame(height: 96)
        .padding(.horizontal, 24).padding(.bottom, 8)
    }

    private var flashSymbol: String {
        switch camera.flash {
        case .on: "bolt.fill"
        case .off: "bolt.slash.fill"
        default: "bolt.badge.automatic.fill"
        }
    }
    private var flashTitle: String {
        switch camera.flash {
        case .on: "打开"
        case .off: "关闭"
        default: "自动"
        }
    }
    private var zoomTitle: String {
        let zoom = camera.zoom
        return abs(zoom.rounded() - zoom) < 0.05 ? "\(Int(zoom.rounded()))×" : String(format: "%.1f×", zoom)
    }
}

/// Holds `CameraView` portrait however the phone is held, as UIKit's own camera does; a SwiftUI
/// cover follows the app's orientations.
final class CameraHostingController: UIHostingController<CameraView> {
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .portrait }
    override var prefersStatusBarHidden: Bool { true }
}

/// The capture session and what the screen shows of it. Session work runs on its own queue;
/// what the screen reads changes on the main thread.
@Observable
final class CameraCapture: @unchecked Sendable {
    enum Status { case starting, running, denied, unavailable }
    private(set) var status = Status.starting
    private(set) var flash = AVCaptureDevice.FlashMode.auto
    private(set) var flashAvailable = false
    private(set) var capturing = false
    /// The lens setting in device units, of which `wide` is 1× (an ultra-wide lens makes it 2).
    private(set) var factor: CGFloat = 1
    private(set) var wide: CGFloat = 1
    var zoom: CGFloat { factor / wide }

    @ObservationIgnored let session = AVCaptureSession()
    @ObservationIgnored private let output = AVCapturePhotoOutput()
    /// Frames as the preview shows them, for the shutter to freeze one at once.
    @ObservationIgnored private let frames = AVCaptureVideoDataOutput()
    @ObservationIgnored private let grabber = FrameGrabber()
    @ObservationIgnored private var framesAdded = false
    @ObservationIgnored private let queue = DispatchQueue(label: "com.meerkat.camera")
    @ObservationIgnored private var device: AVCaptureDevice?
    @ObservationIgnored private var position = AVCaptureDevice.Position.back
    @ObservationIgnored private var zoomRange: ClosedRange<CGFloat> = 1...1
    @ObservationIgnored private weak var previewLayer: AVCaptureVideoPreviewLayer?
    @ObservationIgnored private var rotation: AVCaptureDevice.RotationCoordinator?
    @ObservationIgnored private var rotationObservation: NSKeyValueObservation?
    /// Held until the photo arrives; the output does not keep it.
    @ObservationIgnored private var delegate: PhotoDelegate?
    /// Closed while the session was still being set up: it must not start after.
    @ObservationIgnored private var stopped = false

    @MainActor func start() async {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: break
        case .notDetermined:
            guard await AVCaptureDevice.requestAccess(for: .video) else { status = .denied; return }
        default: status = .denied; return
        }
        let device = await withCheckedContinuation { done in
            queue.async { done.resume(returning: self.configure(.back)) }
        }
        guard !stopped else { return }
        guard let device else { status = .unavailable; return }
        use(device)
        queue.async { self.session.startRunning() }
        status = .running
    }

    @MainActor func stop() {
        stopped = true
        rotationObservation = nil
        // A photo still being processed would be lost: the session stops once it arrives.
        guard !capturing else { return }
        queue.async { self.session.stopRunning() }
    }

    @MainActor func attach(_ layer: AVCaptureVideoPreviewLayer) {
        previewLayer = layer
        followRotation()
    }

    /// Takes a photo. Hands `shot` at once the frame on screen and a reader of the photo, which
    /// the output delivers once processed; a capture that fails reads nil. The camera is held
    /// until then, though its screen closes before.
    @MainActor func capture(_ shot: @escaping (UIImage?, @escaping () async -> Data?) -> Void) {
        guard status == .running, !capturing else { return }
        capturing = true
        let angle = rotation?.videoRotationAngleForHorizonLevelCapture
        let flash = flashAvailable ? flash : .off
        let photo = Task { () -> Data? in
            let data = await withCheckedContinuation { done in
                let delegate = PhotoDelegate { done.resume(returning: $0) }
                self.delegate = delegate
                queue.async {
                    if let angle, let connection = self.output.connection(with: .video), connection.isVideoRotationAngleSupported(angle) {
                        connection.videoRotationAngle = angle
                    }
                    let settings = AVCapturePhotoSettings()
                    if self.output.supportedFlashModes.contains(flash) { settings.flashMode = flash }
                    self.output.capturePhoto(with: settings, delegate: delegate)
                }
            }
            capturing = false; delegate = nil
            if stopped { queue.async { self.session.stopRunning() } }
            return data
        }
        let read = { await photo.value }
        guard framesAdded else { shot(nil, read); return }
        grabber.next { image in
            DispatchQueue.main.async { shot(image.map { UIImage(cgImage: $0) }, read) }
        }
    }

    @MainActor func cycleFlash() {
        flash = switch flash {
        case .auto: .on
        case .on: .off
        default: .auto
        }
    }

    @MainActor func flip() {
        guard status == .running, !capturing else { return }
        let next: AVCaptureDevice.Position = position == .back ? .front : .back
        queue.async {
            guard let device = self.configure(next) else { return }
            DispatchQueue.main.async {
                self.position = next
                self.use(device)
            }
        }
    }

    /// Focuses and meters on `point`, in the device's 0–1 coordinates.
    func focus(at point: CGPoint) {
        queue.async {
            guard let device = self.device, (try? device.lockForConfiguration()) != nil else { return }
            defer { device.unlockForConfiguration() }
            if device.isFocusPointOfInterestSupported, device.isFocusModeSupported(.continuousAutoFocus) {
                device.focusPointOfInterest = point
                device.focusMode = .continuousAutoFocus
            }
            if device.isExposurePointOfInterestSupported, device.isExposureModeSupported(.continuousAutoExposure) {
                device.exposurePointOfInterest = point
                device.exposureMode = .continuousAutoExposure
            }
        }
    }

    @MainActor func setZoom(_ value: CGFloat) {
        let value = min(max(value, zoomRange.lowerBound), zoomRange.upperBound)
        factor = value
        queue.async {
            guard let device = self.device, (try? device.lockForConfiguration()) != nil else { return }
            device.videoZoomFactor = value
            device.unlockForConfiguration()
        }
    }

    /// On the session queue. Keeps the current camera when `position`'s can't be added.
    private func configure(_ position: AVCaptureDevice.Position) -> AVCaptureDevice? {
        guard let device = Self.camera(position), let input = try? AVCaptureDeviceInput(device: device) else { return nil }
        session.beginConfiguration()
        defer { session.commitConfiguration() }
        session.sessionPreset = .photo
        let previous = session.inputs
        previous.forEach(session.removeInput)
        guard session.canAddInput(input) else {
            previous.forEach(session.addInput)
            return nil
        }
        session.addInput(input)
        if !session.outputs.contains(output) {
            guard session.canAddOutput(output) else { return nil }
            session.addOutput(output)
        }
        if !session.outputs.contains(frames), session.canAddOutput(frames) {
            frames.alwaysDiscardsLateVideoFrames = true
            frames.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
            frames.setSampleBufferDelegate(grabber, queue: grabber.queue)
            session.addOutput(frames)
        }
        framesAdded = session.outputs.contains(frames)
        // Mirrored as the preview is, so the frozen frame is what was on screen.
        if let connection = frames.connection(with: .video), connection.isVideoMirroringSupported {
            connection.automaticallyAdjustsVideoMirroring = false
            connection.isVideoMirrored = position == .front
        }
        // Starts at 1×, the wide lens.
        if (try? device.lockForConfiguration()) != nil {
            device.videoZoomFactor = Self.wideFactor(device)
            device.unlockForConfiguration()
        }
        return device
    }

    @MainActor private func use(_ device: AVCaptureDevice) {
        self.device = device
        wide = Self.wideFactor(device)
        factor = wide
        zoomRange = device.minAvailableVideoZoomFactor...max(device.minAvailableVideoZoomFactor, min(device.maxAvailableVideoZoomFactor, wide * 10))
        flashAvailable = output.supportedFlashModes.contains(.on)
        followRotation()
    }

    /// Keeps the preview and its frames upright, and reads which way the phone is held for the photo.
    @MainActor private func followRotation() {
        guard let device, let previewLayer else { return }
        let rotation = AVCaptureDevice.RotationCoordinator(device: device, previewLayer: previewLayer)
        self.rotation = rotation
        rotationObservation = rotation.observe(\.videoRotationAngleForHorizonLevelPreview, options: [.initial, .new]) { [weak self, weak previewLayer] rotation, _ in
            let angle = rotation.videoRotationAngleForHorizonLevelPreview
            DispatchQueue.main.async {
                guard let connection = previewLayer?.connection, connection.isVideoRotationAngleSupported(angle) else { return }
                connection.videoRotationAngle = angle
            }
            self?.queue.async {
                guard let connection = self?.frames.connection(with: .video), connection.isVideoRotationAngleSupported(angle) else { return }
                connection.videoRotationAngle = angle
            }
        }
    }

    private static func camera(_ position: AVCaptureDevice.Position) -> AVCaptureDevice? {
        // Virtual devices switch lenses as the zoom changes, as the Camera app does.
        let types: [AVCaptureDevice.DeviceType] = position == .back
            ? [.builtInTripleCamera, .builtInDualWideCamera, .builtInDualCamera, .builtInWideAngleCamera]
            : [.builtInTrueDepthCamera, .builtInWideAngleCamera]
        return types.lazy.compactMap { AVCaptureDevice.default($0, for: .video, position: position) }.first
    }

    /// The zoom factor of the wide lens: past the ultra-wide when the device starts with one.
    private static func wideFactor(_ device: AVCaptureDevice) -> CGFloat {
        guard device.constituentDevices.first?.deviceType == .builtInUltraWideCamera,
              let factor = device.virtualDeviceSwitchOverVideoZoomFactors.first else { return 1 }
        return CGFloat(truncating: factor)
    }
}

/// Hands over the next frame the preview shows, as an image.
private final class FrameGrabber: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    let queue = DispatchQueue(label: "com.meerkat.camera.frames")
    private static let context = CIContext()
    /// Touched only on `queue`.
    private var waiting: (id: UUID, done: (CGImage?) -> Void)?

    func next(_ done: @escaping (CGImage?) -> Void) {
        queue.async {
            let id = UUID()
            self.waiting = (id, done)
            // No frame comes while the session is interrupted.
            self.queue.asyncAfter(deadline: .now() + 0.3) {
                guard let waiting = self.waiting, waiting.id == id else { return }
                self.waiting = nil
                waiting.done(nil)
            }
        }
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        guard let done = waiting?.done else { return }
        waiting = nil
        guard let buffer = sampleBuffer.imageBuffer else { done(nil); return }
        let image = CIImage(cvPixelBuffer: buffer)
        done(Self.context.createCGImage(image, from: image.extent))
    }
}

private final class PhotoDelegate: NSObject, AVCapturePhotoCaptureDelegate {
    let onPhoto: (Data?) -> Void
    init(onPhoto: @escaping (Data?) -> Void) { self.onPhoto = onPhoto }
    func photoOutput(_ output: AVCapturePhotoOutput, didFinishProcessingPhoto photo: AVCapturePhoto, error: Error?) {
        onPhoto(error == nil ? photo.fileDataRepresentation() : nil)
    }
}

/// The live picture, which focuses where it is tapped and zooms as it is pinched.
private struct CameraPreview: UIViewRepresentable {
    let camera: CameraCapture
    /// Where the tap landed, in the view's own points.
    let onFocus: (CGPoint) -> Void
    /// A pinch began (true) or ended (false).
    let onZoom: (Bool) -> Void

    func makeUIView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.previewLayer.session = camera.session
        view.previewLayer.videoGravity = .resizeAspectFill
        view.addGestureRecognizer(UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.tap)))
        view.addGestureRecognizer(UIPinchGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.pinch)))
        camera.attach(view.previewLayer)
        return view
    }
    func updateUIView(_ view: PreviewView, context: Context) { context.coordinator.parent = self }
    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    final class Coordinator: NSObject {
        var parent: CameraPreview
        private var start: CGFloat = 1
        init(parent: CameraPreview) { self.parent = parent }

        @MainActor @objc func tap(_ recognizer: UITapGestureRecognizer) {
            guard let view = recognizer.view as? PreviewView else { return }
            let point = recognizer.location(in: view)
            parent.camera.focus(at: view.previewLayer.captureDevicePointConverted(fromLayerPoint: point))
            parent.onFocus(point)
        }
        @MainActor @objc func pinch(_ recognizer: UIPinchGestureRecognizer) {
            switch recognizer.state {
            case .began:
                start = parent.camera.factor
                parent.onZoom(true)
            case .changed:
                parent.camera.setZoom(start * recognizer.scale)
            default:
                parent.onZoom(false)
            }
        }
    }
}

private final class PreviewView: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
}

private struct ShutterStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        ZStack {
            Circle().strokeBorder(.white, lineWidth: 4).frame(width: 76, height: 76)
            Circle().fill(.white).frame(width: 62, height: 62)
                .scaleEffect(configuration.isPressed ? 0.9 : 1)
        }
        .contentShape(Circle())
        .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

private struct CameraIconStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 18, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: 44, height: 44)
            .modifier(FloatingGlassSurface(shape: Circle(), interactive: true))
            .contentShape(Circle())
            .opacity(configuration.isPressed ? 0.72 : 1)
    }
}
