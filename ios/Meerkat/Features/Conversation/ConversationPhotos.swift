import AVFoundation
import SwiftUI
import Photos
import PhotosUI
import ImageIO
import UniformTypeIdentifiers
import MeerkatKit

/// Downsample before decoding; export without source metadata (including location).
enum ConversationPhotoPreparation {
    static func prepare(_ data: Data, budget: Int) throws -> DraftPhoto {
        guard budget >= 1024, let source = CGImageSourceCreateWithData(data as CFData, nil) else {
            throw BridgeFailure.host("invalid_image")
        }
        var edge = 1600
        while edge >= 240 {
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: edge,
                kCGImageSourceShouldCacheImmediately: true]
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
                throw BridgeFailure.host("invalid_image")
            }
            for quality in [0.8, 0.6, 0.4] {
                let output = NSMutableData()
                guard let destination = CGImageDestinationCreateWithData(output, UTType.jpeg.identifier as CFString, 1, nil) else {
                    throw BridgeFailure.host("invalid_image")
                }
                CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
                if CGImageDestinationFinalize(destination), output.length <= budget {
                    return DraftPhoto(data: output as Data, mediaType: "image/jpeg")
                }
            }
            edge = Int(Double(edge) * 0.75)
        }
        throw BridgeFailure.host("attachments_too_large")
    }
}

/// A photo taken or picked that is still being read and prepared: its slot in the strip shows
/// what was on screen when it was taken, under a spinner.
struct PendingPhoto: Identifiable {
    let id = UUID()
    let preview: UIImage?
}

/// The message's photos, inside the composer above the text, then those still being prepared.
struct DraftPhotoStrip: View {
    let photos: [DraftPhoto]
    var pending: [PendingPhoto] = []
    /// Nil while the photos can't be changed, such as during sending.
    let remove: ((String) -> Void)?
    @State private var opened: OpenedPhotos<DraftPhoto>?
    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(Array(photos.enumerated()), id: \.element.id) { index, photo in
                    Button { opened = OpenedPhotos(items: photos, index: index) } label: {
                        if let image = UIImage(data: photo.data) {
                            Image(uiImage: image).resizable().scaledToFill()
                        } else {
                            Color.secondary.opacity(0.2)
                        }
                    }
                    .frame(width: 64, height: 64).clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .buttonStyle(.plain)
                    .accessibilityLabel("查看待发送照片")
                    .overlay(alignment: .topTrailing) {
                        if let remove {
                            Button { remove(photo.id) } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .font(.system(size: 20))
                                    .symbolRenderingMode(.palette)
                                    .foregroundStyle(.white, .black.opacity(0.6))
                                    .padding(4)
                                    .frame(width: 28, height: 28, alignment: .topTrailing)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("移除照片")
                        }
                    }
                }
                ForEach(pending) { photo in
                    Group {
                        if let preview = photo.preview {
                            Image(uiImage: preview).resizable().scaledToFill()
                        } else {
                            Color.secondary.opacity(0.2)
                        }
                    }
                    .frame(width: 64, height: 64)
                    .overlay { Color.black.opacity(0.3) }
                    .overlay { ProgressView().tint(.white) }
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .accessibilityElement()
                    .accessibilityLabel("正在准备照片")
                }
            }
            .padding(.horizontal, 12).padding(.top, 12)
        }
        .scrollIndicators(.hidden)
        .fullScreenCover(item: $opened) { opened in
            PhotoPager(items: opened.items, start: opened.index) { DraftPhotoPage(photo: $0) }
        }
    }
}

/// Photos opened full screen: those shown together when one was tapped, and its place among them.
struct OpenedPhotos<Item>: Identifiable {
    let id = UUID()
    let items: [Item]
    let index: Int
}

/// Shared full-screen gallery for draft and message photos.
struct PhotoPager<Item, Page: View>: View {
    @Environment(\.dismiss) private var dismiss
    let items: [Item]
    let page: (Item) -> Page
    @State private var selection: Int
    @State private var indicatorVisible = false
    @GestureState private var interacting = false
    @State private var imageInteracting = false
    @State private var interactionRevision = 0

    init(items: [Item], start: Int, @ViewBuilder page: @escaping (Item) -> Page) {
        self.items = items; self.page = page
        _selection = State(initialValue: min(max(start, 0), max(items.count - 1, 0)))
        _indicatorVisible = State(initialValue: items.count > 1)
    }

    var body: some View {
        NavigationStack {
            TabView(selection: $selection) {
                ForEach(items.indices, id: \.self) { index in
                    page(items[index])
                        .environment(\.photoInteraction, imageInteraction)
                        .environment(\.closePhotoPreview, { dismiss() })
                        .tag(index)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .background(Color.black.ignoresSafeArea())
            .simultaneousGesture(DragGesture(minimumDistance: 0)
                .updating($interacting) { _, active, _ in active = true })
            .onChange(of: interacting) { _, _ in revealIndicator() }
            .overlay(alignment: .bottom) {
                if items.count > 1 {
                    PhotoPageIndicator(count: items.count, selection: selection)
                        .frame(height: 36).padding(.bottom, 12)
                        .opacity(indicatorVisible ? 1 : 0)
                        .allowsHitTesting(false)
                        .accessibilityHidden(!indicatorVisible)
                }
            }
            .onChange(of: selection) { _, _ in revealIndicator() }
            .task(id: interactionRevision) {
                guard indicatorVisible, !interacting, !imageInteracting else { return }
                do { try await Task.sleep(for: .seconds(1.5)) } catch { return }
                withAnimation(.easeOut(duration: 0.2)) { indicatorVisible = false }
            }
            .navigationTitle("照片")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } } }
            .toolbarColorScheme(.dark, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
    }

    private func imageInteraction(_ active: Bool) {
        imageInteracting = active
        revealIndicator()
    }

    private func revealIndicator() {
        interactionRevision += 1
        withAnimation(.easeOut(duration: 0.15)) { indicatorVisible = true }
    }
}

private struct PhotoInteractionKey: EnvironmentKey {
    static let defaultValue: (Bool) -> Void = { _ in }
}
private struct ClosePhotoPreviewKey: EnvironmentKey {
    static let defaultValue: () -> Void = {}
}
private extension EnvironmentValues {
    var photoInteraction: (Bool) -> Void {
        get { self[PhotoInteractionKey.self] }
        set { self[PhotoInteractionKey.self] = newValue }
    }
    var closePhotoPreview: () -> Void {
        get { self[ClosePhotoPreviewKey.self] }
        set { self[ClosePhotoPreviewKey.self] = newValue }
    }
}

private struct PhotoPageIndicator: UIViewRepresentable {
    let count: Int
    let selection: Int
    func makeUIView(context: Context) -> UIPageControl {
        let control = UIPageControl()
        control.allowsContinuousInteraction = false
        control.backgroundStyle = .prominent
        return control
    }
    func updateUIView(_ control: UIPageControl, context: Context) {
        control.numberOfPages = count
        control.currentPage = selection
    }
}

/// UIKit owns pinch/pan arbitration; the pager owns horizontal drags at the fitted scale.
private struct ZoomablePhoto: UIViewRepresentable {
    let image: UIImage
    @Environment(\.photoInteraction) private var interaction
    @Environment(\.closePhotoPreview) private var close

    func makeUIView(context: Context) -> PhotoZoomView { PhotoZoomView() }
    func updateUIView(_ view: PhotoZoomView, context: Context) {
        view.interaction = interaction
        view.close = close
        view.show(image)
    }
}

private final class PhotoZoomView: UIView, UIScrollViewDelegate, UIGestureRecognizerDelegate {
    private let scroll = UIScrollView()
    private let photo = UIImageView()
    private var lastSize = CGSize.zero
    private var zooming = false
    private var panning = false
    var interaction: (Bool) -> Void = { _ in }
    var close: () -> Void = {}

    override init(frame: CGRect) {
        super.init(frame: frame)
        scroll.delegate = self
        scroll.minimumZoomScale = 1
        scroll.maximumZoomScale = 5
        scroll.showsHorizontalScrollIndicator = false
        scroll.showsVerticalScrollIndicator = false
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.panGestureRecognizer.isEnabled = false
        addSubview(scroll)
        scroll.addSubview(photo)
        photo.contentMode = .scaleAspectFit
        let doubleTap = UITapGestureRecognizer(target: self, action: #selector(doubleTapped(_:)))
        doubleTap.numberOfTapsRequired = 2
        addGestureRecognizer(doubleTap)
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
        tap.require(toFail: doubleTap)
        addGestureRecognizer(tap)
        let downward = UIPanGestureRecognizer(target: self, action: #selector(dragged(_:)))
        downward.delegate = self
        addGestureRecognizer(downward)
        isAccessibilityElement = true
        accessibilityLabel = "照片"
        accessibilityHint = "双指缩放，双击放大或还原，原始比例下向下滑动关闭"
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func show(_ image: UIImage) {
        guard photo.image !== image else { return }
        let firstImage = photo.image == nil
        // A page keeps its identity as the thumbnail is replaced by the original.
        // Keep its geometry and viewport so a download cannot interrupt a gesture.
        photo.image = image
        if firstImage { reset() }
    }
    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.size != lastSize else { return }
        lastSize = bounds.size
        reset()
    }
    private func reset() {
        scroll.setZoomScale(1, animated: false)
        scroll.frame = bounds
        let imageSize = photo.image?.size ?? bounds.size
        let ratio = min(bounds.width / max(imageSize.width, 1), bounds.height / max(imageSize.height, 1))
        photo.frame = CGRect(origin: .zero, size: CGSize(width: imageSize.width * ratio, height: imageSize.height * ratio))
        scroll.contentSize = photo.bounds.size
        centerPhoto()
        scroll.panGestureRecognizer.isEnabled = false
        transform = .identity
    }
    func viewForZooming(in scrollView: UIScrollView) -> UIView? { photo }
    func scrollViewWillBeginZooming(_ scrollView: UIScrollView, with view: UIView?) {
        zooming = true
        reportInteraction()
    }
    func scrollViewDidZoom(_ scrollView: UIScrollView) {
        scroll.panGestureRecognizer.isEnabled = scroll.zoomScale > 1.01
        centerPhoto()
    }
    private func centerPhoto() {
        let vertical = max(0, (scroll.bounds.height - scroll.contentSize.height) / 2)
        let horizontal = max(0, (scroll.bounds.width - scroll.contentSize.width) / 2)
        scroll.contentInset = UIEdgeInsets(top: vertical, left: horizontal, bottom: vertical, right: horizontal)
    }
    func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
        zooming = false
        reportInteraction()
    }
    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        panning = true
        reportInteraction()
    }
    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
        panning = decelerate
        reportInteraction()
    }
    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) {
        panning = false
        reportInteraction()
    }
    private func reportInteraction() { interaction(zooming || panning) }
    @objc private func tapped() { reportInteraction() }
    @objc private func doubleTapped(_ gesture: UITapGestureRecognizer) {
        reportInteraction()
        if scroll.zoomScale > 1.01 {
            scroll.setZoomScale(1, animated: true)
        } else {
            let point = gesture.location(in: photo)
            let size = CGSize(width: scroll.bounds.width / 2.5, height: scroll.bounds.height / 2.5)
            scroll.zoom(to: CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2,
                                   width: size.width, height: size.height), animated: true)
        }
    }
    override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        guard let pan = gestureRecognizer as? UIPanGestureRecognizer else { return true }
        let velocity = pan.velocity(in: self)
        return scroll.zoomScale <= 1.01 && pan.numberOfTouches == 1
            && velocity.y > 0 && velocity.y > abs(velocity.x) * 1.3
    }
    @objc private func dragged(_ gesture: UIPanGestureRecognizer) {
        let distance = max(0, gesture.translation(in: superview).y)
        switch gesture.state {
        case .began: interaction(true)
        case .changed: transform = CGAffineTransform(translationX: 0, y: distance)
        case .ended:
            interaction(false)
            if distance > 120 || (distance > 30 && gesture.velocity(in: self).y > 800) { close() }
            UIView.animate(withDuration: 0.2) { self.transform = .identity }
        case .cancelled, .failed:
            interaction(false)
            UIView.animate(withDuration: 0.2) { self.transform = .identity }
        default: break
        }
    }
}

/// A photo of the draft, decoded off the main thread so that swiping to it doesn't stall.
private struct DraftPhotoPage: View {
    let photo: DraftPhoto
    @State private var image: UIImage?
    var body: some View {
        ZStack {
            if let image {
                ZoomablePhoto(image: image)
            } else {
                ProgressView().tint(.white)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: photo.id) { image = await ConversationImageDecoding.decode(photo.data, maxPixel: 4096) }
    }
}

/// The library's latest photos, newest first, for the "+" sheet. The library is asked for the first
/// time the sheet opens; under limited access only the photos allowed show, and none when refused.
@MainActor @Observable final class RecentPhotos {
    private(set) var assets: [PHAsset] = []
    private(set) var thumbnails: [String: UIImage] = [:]
    @ObservationIgnored private let images = PHCachingImageManager()
    @ObservationIgnored private var requested: Set<String> = []

    func load() async {
        var status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
        if status == .notDetermined { status = await PHPhotoLibrary.requestAuthorization(for: .readWrite) }
        guard status == .authorized || status == .limited else { return }
        let options = PHFetchOptions()
        options.sortDescriptors = [NSSortDescriptor(key: "creationDate", ascending: false)]
        options.fetchLimit = 30
        let result = PHAsset.fetchAssets(with: .image, options: options)
        assets = result.objects(at: IndexSet(integersIn: 0..<result.count))
    }

    /// Asks once for `asset`'s square thumbnail, `pixels` on a side; a rough one may come first.
    func requestThumbnail(_ asset: PHAsset, pixels: CGFloat) {
        let id = asset.localIdentifier
        guard requested.insert(id).inserted else { return }
        let options = PHImageRequestOptions()
        options.deliveryMode = .opportunistic
        options.resizeMode = .fast
        options.isNetworkAccessAllowed = true
        images.requestImage(for: asset, targetSize: CGSize(width: pixels, height: pixels), contentMode: .aspectFill,
                            options: options) { image, _ in
            guard let image else { return }
            Task { @MainActor in self.thumbnails[id] = image }
        }
    }

    /// The photos `ids` name, in that order, as the composer takes them: each shows its thumbnail
    /// until its data, as the library keeps it (from iCloud if need be), is read.
    func originals(_ ids: [String]) -> [PhotoOriginal] {
        ids.compactMap { id in assets.first { $0.localIdentifier == id } }.map { asset in
            PhotoOriginal(preview: thumbnails[asset.localIdentifier]) {
                let options = PHImageRequestOptions()
                options.isNetworkAccessAllowed = true
                options.deliveryMode = .highQualityFormat
                options.version = .current
                return try await withCheckedThrowingContinuation { done in
                    PHImageManager.default().requestImageDataAndOrientation(for: asset, options: options) { data, _, _, info in
                        if let error = info?[PHImageErrorKey] as? Error { done.resume(throwing: error) } else { done.resume(returning: data) }
                    }
                }
            }
        }
    }
}

/// The "+" sheet's top row, as the Claude app has it: the camera, then the library's latest photos,
/// running off the sheet's edges. A tap chooses a photo, up to `room` with the camera's shot, and a
/// second lets it go.
struct RecentPhotoStrip: View {
    let library: RecentPhotos
    let room: Int
    /// The photos chosen, by identifier, in the order they were.
    @Binding var chosen: [String]
    let camera: () -> Void
    @Environment(\.displayScale) private var displayScale
    private let side: CGFloat = 100
    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: InterfaceStyle.Radius.group, style: .continuous)
    }
    private var full: Bool { chosen.count >= room }

    var body: some View {
        ScrollView(.horizontal) {
            LazyHStack(spacing: InterfaceStyle.Spacing.small) {
                Button(action: camera) {
                    VStack(spacing: 6) {
                        Image(systemName: "camera").font(.title2)
                        Text("相机").lineLimit(1).minimumScaleFactor(0.7)
                    }
                    .foregroundStyle(Color.primary)
                    .frame(width: side, height: side)
                    .background(InterfaceStyle.surface, in: shape)
                }
                .disabled(full || !PhotoSource.cameraAvailable)
                ForEach(library.assets, id: \.localIdentifier) { tile($0) }
            }
            .buttonStyle(PhotoTileStyle())
            // The camera lines up with the cards below.
            .scenePadding(.horizontal)
        }
        // Its own height, not all the sheet's: above the list, it pushed the rows out of sight.
        .frame(height: side)
        .scrollIndicators(.hidden)
        .scrollClipDisabled()
        .sensoryFeedback(.selection, trigger: chosen)
    }

    private func tile(_ asset: PHAsset) -> some View {
        let id = asset.localIdentifier
        let picked = chosen.contains(id)
        return Button {
            if picked { chosen.removeAll { $0 == id } } else { chosen.append(id) }
        } label: {
            InterfaceStyle.surface
                .overlay {
                    if let image = library.thumbnails[id] { Image(uiImage: image).resizable().scaledToFill() }
                }
                .frame(width: side, height: side)
                .clipShape(shape)
                .overlay {
                    if picked { shape.strokeBorder(InterfaceStyle.accent, lineWidth: 3) }
                }
                .overlay(alignment: .topTrailing) {
                    if picked {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.title3)
                            .symbolRenderingMode(.palette)
                            .foregroundStyle(.white, InterfaceStyle.accent)
                            .padding(8)
                    }
                }
        }
        .disabled(!picked && full)
        .accessibilityLabel("照片")
        .accessibilityValue(asset.creationDate?.formatted(date: .abbreviated, time: .shortened) ?? "")
        .accessibilityAddTraits(picked ? .isSelected : [])
        .onAppear { library.requestThumbnail(asset, pixels: side * displayScale) }
    }
}

/// A tile fades while pressed, and more while it can't be chosen.
private struct PhotoTileStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(!isEnabled ? 0.4 : configuration.isPressed ? 0.72 : 1)
            .contentShape(Rectangle())
    }
}

/// Where the composer's "+" takes a photo from.
enum PhotoSource {
    case library, camera
    static let cameraAvailable = AVCaptureDevice.default(for: .video) != nil
}

/// One photo taken or picked: what to show for it until it is ready, and a reader of its data,
/// in whatever format it came in.
struct PhotoOriginal {
    var preview: UIImage?
    let read: () async throws -> Data?
}

/// Presents the camera or the photo library from where it sits, and closes it before handing back
/// what was taken or picked: SwiftUI updates what presented it only once that is back in the
/// window, so it could neither close it nor take what it hands back until then.
struct PhotoSourcePresenter: UIViewControllerRepresentable {
    let source: PhotoSource?
    /// How many photos the library lets the person pick.
    let room: Int
    /// Where a photo added now shows in the composer, in the window: a shot shrinks into it.
    var landing = CGRect.zero
    /// Each photo taken or picked; empty when closed without one.
    let onFinish: ([PhotoOriginal]) -> Void

    func makeUIViewController(context: Context) -> UIViewController {
        let anchor = UIViewController()
        anchor.view.isUserInteractionEnabled = false
        return anchor
    }
    func updateUIViewController(_ anchor: UIViewController, context: Context) {
        let coordinator = context.coordinator
        coordinator.onFinish = onFinish
        coordinator.landing = landing
        guard let source, coordinator.presented == nil else { return }
        let controller: UIViewController
        switch source {
        case .camera:
            controller = CameraHostingController(rootView: CameraView(
                onClose: { [weak coordinator] in coordinator?.close(with: []) },
                onShot: { [weak coordinator] shot in coordinator?.land(shot) }))
            controller.modalPresentationStyle = .fullScreen
            // The portrait camera turns a landscape screen; a shot can't shrink across that turn.
            coordinator.shrinks = anchor.view.window?.windowScene?.interfaceOrientation.isPortrait ?? false
        case .library:
            var configuration = PHPickerConfiguration()
            configuration.filter = .images
            configuration.selectionLimit = max(1, room)
            let picker = PHPickerViewController(configuration: configuration)
            picker.delegate = coordinator
            controller = picker
        }
        coordinator.presented = controller
        // Not while SwiftUI is updating the view.
        DispatchQueue.main.async { anchor.present(controller, animated: true) }
    }
    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    final class Coordinator: NSObject, PHPickerViewControllerDelegate {
        var onFinish: ([PhotoOriginal]) -> Void
        var landing = CGRect.zero
        var shrinks = false
        /// Held until closed, so that an update meanwhile doesn't present it again.
        var presented: UIViewController?
        init(onFinish: @escaping ([PhotoOriginal]) -> Void) { self.onFinish = onFinish }

        func close(with originals: [PhotoOriginal]) {
            guard let presented else { return }
            presented.dismiss(animated: true) {
                self.presented = nil
                self.onFinish(originals)
            }
        }

        /// The frame on screen shrinks from the viewfinder into its slot in the composer, once the
        /// camera and what presented it (the "+" sheet) are gone at once. The slot shows the same
        /// frame while the photo is prepared, so the flying one goes as it lands.
        @MainActor func land(_ shot: CameraShot) {
            guard let presented else { return }
            guard shrinks, !landing.isEmpty, let frame = shot.photo.preview, let window = presented.view.window else {
                close(with: [shot.photo]); return
            }
            let flying = UIImageView(image: frame)
            flying.contentMode = .scaleAspectFill
            flying.clipsToBounds = true
            flying.layer.cornerCurve = .continuous
            flying.frame = shot.area
            window.addSubview(flying)
            let landing = landing
            // Dismissed together from beneath: closing only the camera left the sheet to SwiftUI,
            // which closed it while the shot was already shrinking over it.
            let beneath = presented.presentingViewController?.presentingViewController ?? presented.presentingViewController
            beneath?.dismiss(animated: false) {
                self.presented = nil
                self.onFinish([shot.photo])
                UIView.animate(withDuration: 0.5, delay: 0, usingSpringWithDamping: 0.88, initialSpringVelocity: 0) {
                    flying.frame = landing
                    flying.layer.cornerRadius = 12
                } completion: { _ in
                    UIView.animate(withDuration: 0.12) { flying.alpha = 0 } completion: { _ in flying.removeFromSuperview() }
                }
            }
        }
        func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
            close(with: results.map { result in PhotoOriginal { try await result.itemProvider.imageData() } })
        }
    }
}

private extension NSItemProvider {
    func imageData() async throws -> Data? {
        try await withCheckedThrowingContinuation { done in
            _ = loadDataRepresentation(forTypeIdentifier: UTType.image.identifier) { data, error in
                if let error { done.resume(throwing: error) } else { done.resume(returning: data) }
            }
        }
    }
}

extension ConversationPhotoPreparation {
    /// Prepares `originals` to the Host's budget off the main thread and adds them to the draft,
    /// each holding a slot in `pending` until then; what goes wrong is said in `error`. Runs on
    /// after the sheet that asked for it closes.
    @MainActor static func attach(_ originals: [PhotoOriginal], budget: @escaping (Int) -> Int,
                                  add: @escaping ([DraftPhoto]) -> Void,
                                  pending: Binding<[PendingPhoto]>, error failure: Binding<String?>) {
        guard !originals.isEmpty, pending.wrappedValue.isEmpty else { return }
        let slots = originals.map { PendingPhoto(preview: $0.preview) }
        pending.wrappedValue = slots; failure.wrappedValue = nil
        Task {
            defer { pending.wrappedValue.removeAll { slot in slots.contains { $0.id == slot.id } } }
            do {
                // What the Host advertises, shared among the photos added together.
                let budget = budget(originals.count)
                var prepared: [DraftPhoto] = []
                for original in originals {
                    guard let data = try await original.read() else { throw BridgeFailure.host("invalid_image") }
                    let photo = try await Task.detached(priority: .userInitiated) {
                        try prepare(data, budget: budget)
                    }.value
                    prepared.append(photo)
                }
                add(prepared)
            } catch { failure.wrappedValue = "照片准备失败：" + error.localizedDescription }
        }
    }
}

private struct ConversationImageLoaderKey: EnvironmentKey {
    static let defaultValue: ConversationImageLoader? = nil
}

extension EnvironmentValues {
    /// Reads history images through the Host connection; nil where no connection hosts the screen.
    var conversationImages: ConversationImageLoader? {
        get { self[ConversationImageLoaderKey.self] }
        set { self[ConversationImageLoaderKey.self] = newValue }
    }
}

private struct StaleConversationImagesKey: EnvironmentKey {
    static let defaultValue: (@MainActor () -> Void)? = nil
}

extension EnvironmentValues {
    /// Reads the shown messages again, set by the screen whose store holds them: an image the Host
    /// no longer has (`image_not_found`) changed its id, and the row gets the current one. Nil where
    /// nothing can be read again.
    var refreshConversationImages: (@MainActor () -> Void)? {
        get { self[StaleConversationImagesKey.self] }
        set { self[StaleConversationImagesKey.self] = newValue }
    }
}

/// One loader for the connection, so rows that scroll away and come back reuse what was read.
/// Image reads are catalog requests, which are not tied to the controlled session.
struct ConversationImagesHost: ViewModifier {
    @State private var loader: ConversationImageLoader

    let sourceFilter: SessionSourceFilter

    init(bridge: BridgeClient, sourceFilter: SessionSourceFilter) {
        self.sourceFilter = sourceFilter
        let loader = ConversationImageLoader(bridge: bridge)
        loader.setSourceFilter(sourceFilter)
        _loader = State(initialValue: loader)
    }

    func body(content: Content) -> some View {
        content.environment(\.conversationImages, loader)
            .onChange(of: sourceFilter) { _, filter in loader.setSourceFilter(filter) }
    }
}

/// The images of a user message, right-aligned above its bubble.
struct ConversationImageRow: View {
    @Environment(\.refreshConversationImages) private var refresh
    let images: [ConversationImage]
    @State private var opened: OpenedPhotos<ConversationImage>?
    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                // Each occurrence has its own slot. A new image in that slot gets fresh state.
                ForEach(Array(images.enumerated()), id: \.offset) { index, image in
                    ConversationImageView(image: image) { opened = OpenedPhotos(items: images, index: index) }
                        .id(image.id)
                }
            }
            .padding(.leading, 24)
        }
        .scrollIndicators(.hidden)
        .defaultScrollAnchor(.trailing)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .fixedSize(horizontal: false, vertical: true)
        .fullScreenCover(item: $opened) { opened in
            PhotoPager(items: opened.items, start: opened.index) { ConversationImagePage(image: $0) }
                .environment(\.refreshConversationImages, refresh)
        }
    }
}

private enum ConversationImageDecoding {
    static func decode(_ data: Data, maxPixel: Int) async -> UIImage? {
        let cgImage = await Task.detached(priority: .userInitiated) { () -> CGImage? in
            guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
            return CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: maxPixel
            ] as CFDictionary)
        }.value
        return cgImage.map { UIImage(cgImage: $0) }
    }
}

/// A message image at 120 pt high. Tap opens it full screen; an image that failed to read can be retried.
struct ConversationImageView: View {
    @Environment(\.conversationImages) private var loader
    @Environment(\.refreshConversationImages) private var refresh
    let image: ConversationImage
    /// Opens it full screen, among the message's other images.
    let open: () -> Void
    @State private var thumbnail: UIImage?
    @State private var failed = false
    @State private var attempt = 0

    private var width: CGFloat {
        guard let w = image.width, let h = image.height, w > 0, h > 0 else { return 120 }
        return min(max(120 * CGFloat(w) / CGFloat(h), 48), 280)
    }

    var body: some View {
        Button {
            if thumbnail != nil { open() } else if failed && !image.unavailable { failed = false; attempt += 1 }
        } label: {
            Group {
                if let thumbnail {
                    Image(uiImage: thumbnail).resizable().scaledToFill()
                } else if failed || image.unavailable {
                    VStack(spacing: 6) {
                        Image(systemName: "photo.badge.exclamationmark")
                        Text("照片不可用").font(.caption)
                        if !image.unavailable { Text("轻点重试").font(.caption2) }
                    }.foregroundStyle(.secondary).frame(width: 120, height: 120).background(.quaternary)
                } else { ProgressView().frame(width: width, height: 120).background(.quaternary) }
            }
            .frame(width: thumbnail == nil && (failed || image.unavailable) ? 120 : width, height: 120)
            .clipShape(RoundedRectangle(cornerRadius: 12))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(image.unavailable ? "照片不可用" : failed ? "照片不可用，轻点重试" : "查看照片")
        .task(id: attempt) {
            guard !image.unavailable, thumbnail == nil, let loader else { failed = !image.unavailable && loader == nil; return }
            do {
                let data = try await loader.load(image, variant: .thumbnail, stale: refresh)
                guard let decoded = await ConversationImageDecoding.decode(data, maxPixel: 480) else {
                    throw BridgeFailure.host("invalid_image")
                }
                try Task.checkCancellation()
                thumbnail = decoded
            } catch is CancellationError {} catch { failed = true }
        }
    }
}

/// One image of a pager: its thumbnail at once (read already when its row showed it) while the
/// original is read, then the original in its place.
struct ConversationImagePage: View {
    @Environment(\.conversationImages) private var loader
    @Environment(\.refreshConversationImages) private var refresh
    let image: ConversationImage
    @State private var thumbnail: UIImage?
    @State private var original: UIImage?
    @State private var failed = false
    @State private var attempt = 0

    var body: some View {
        ZStack {
            if let shown = original ?? thumbnail {
                ZoomablePhoto(image: shown)
            }
            if original == nil {
                if failed || image.unavailable {
                    Button { failed = false; attempt += 1 } label: {
                        VStack(spacing: 6) {
                            Image(systemName: "photo.badge.exclamationmark")
                            Text("照片不可用").font(.caption)
                            if !image.unavailable { Text("轻点重试").font(.caption2) }
                        }.padding(12).background(.thinMaterial, in: RoundedRectangle(cornerRadius: 12))
                    }
                    .buttonStyle(.plain).disabled(image.unavailable)
                } else { ProgressView().tint(.white).frame(maxHeight: .infinity, alignment: .bottom).padding(.bottom, 24) }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: attempt) {
            guard !image.unavailable, original == nil else { return }
            guard let loader else { failed = true; return }
            if thumbnail == nil, let data = try? await loader.load(image, variant: .thumbnail, stale: refresh) {
                thumbnail = await ConversationImageDecoding.decode(data, maxPixel: 480)
            }
            do {
                let data = try await loader.load(image, variant: .original, stale: refresh)
                guard let decoded = await ConversationImageDecoding.decode(data, maxPixel: 4096) else {
                    throw BridgeFailure.host("invalid_image")
                }
                try Task.checkCancellation()
                original = decoded
            } catch is CancellationError {} catch { failed = true }
        }
    }
}
