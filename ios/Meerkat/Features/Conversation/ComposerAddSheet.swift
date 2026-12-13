import MeerkatKit
import SwiftUI

/// What the composer's "+" opens, as the Claude app has it: on top the camera and the library's
/// latest photos, which a tap chooses; below, "照片" for the whole library, then how the session's
/// actions are approved and which model it runs (at which reasoning effort), each a row. Photos
/// taken, picked, or chosen and added go to the composer, with any chosen, and close the sheet;
/// closing the camera or the library without any comes back here.
struct ComposerAddSheet: View {
    @Binding var isPresented: Bool
    /// Nil when the Host takes no photos here.
    let photos: Photos?
    /// Nil when the Host offers no choice.
    let mode: Mode?
    /// Nil when the Host offers no choice.
    var model: Model?
    var reportedModel: String?
    var reportedMode: String?
    @State private var source: PhotoSource?
    @State private var library = RecentPhotos()
    /// The latest photos chosen, by identifier, in the order they were.
    @State private var chosen: [String] = []
    /// How many more the camera or the library may add, beside those chosen.
    private var left: Int { (photos?.room ?? 0) - chosen.count }

    struct Photos {
        /// How many more the message may carry; with none, the rows are disabled.
        let room: Int
        /// Where a photo added now shows in the composer, in the window.
        let landing: CGRect
        let attach: ([PhotoOriginal]) -> Void
    }

    struct Mode {
        /// The picker's title.
        let title: String
        let rows: [PermissionRow]
        let selected: String?
        var note: String?
        var error: String?
        var busy = false
        /// Whether the choice took; the picker stays to show why not.
        let choose: (String) async -> Bool
    }

    struct Model {
        /// Nil while the Host is still reading the Agent's models.
        let rows: [ModelChoice]?
        let selected: String?
        /// What the row says runs now.
        let title: String
        var note: String?
        var error: String?
        var busy = false
        /// Whether the choice took; the picker stays to show why not.
        let choose: (String) async -> Bool
        /// Asks the Host for the models again, while it is still reading them.
        let load: () async -> Void
        /// The reasoning efforts the model chosen or in use takes; none hides the choice.
        var efforts: [String] = []
        var effortSelected: String?
        /// A「默认」level leads, standing for none chosen ("" to `chooseEffort`): the Agent's settings
        /// decide, as a new session's do.
        var unchosenEffort = false
        /// Whether the effort took; nil when none can be chosen.
        var chooseEffort: ((String) async -> Bool)?

        /// What the row calls `model` run at `effort`.
        static func title(_ model: String, effort: String?) -> String {
            effort.map { "\(model) · \(EffortLevel.name($0))" } ?? model
        }
    }

    var body: some View {
        NavigationStack {
            List {
                // Grouped as Settings groups its rows: the whole library apart, the session's together.
                if photos != nil {
                    Section {
                        Button { source = .library } label: { Label("照片", systemImage: "photo.on.rectangle") }
                            .disabled(left <= 0)
                    }
                }
                if mode != nil || model != nil || reportedModel != nil || reportedMode != nil {
                    Section { sessionRows }
                }
            }
            .listStyle(.insetGrouped)
            .listSectionSpacing(.compact)
            .tint(.primary)
            // Above the list, not a row of it: a row kept its card and cut the photos off at its edges.
            .safeAreaInset(edge: .top, spacing: 0) {
                if let photos {
                    RecentPhotoStrip(library: library, room: photos.room, chosen: $chosen) { source = .camera }
                        .padding(.top, InterfaceStyle.Spacing.small)
                }
            }
            .safeAreaInset(edge: .bottom) {
                if let photos, !chosen.isEmpty {
                    Button("添加 \(chosen.count) 张照片") {
                        isPresented = false
                        photos.attach(library.originals(chosen))
                    }
                    .buttonStyle(ActionButtonStyle())
                    .padding(.horizontal, InterfaceStyle.Spacing.page)
                    .padding(.bottom, InterfaceStyle.Spacing.small)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .animation(.snappy, value: chosen.isEmpty)
            .navigationTitle("添加上下文")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { isPresented = false } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("关闭")
                }
            }
        }
        .background {
            PhotoSourcePresenter(source: source, room: left, landing: photos?.landing ?? .zero) { originals in
                source = nil
                guard let photos, !originals.isEmpty else { return }
                // A shot has already closed the sheet along with the camera; it lands in the next
                // slot, so those chosen follow it.
                isPresented = false
                photos.attach(originals + library.originals(chosen))
            }
            .frame(width: 0, height: 0).allowsHitTesting(false)
        }
        .task { if photos != nil { await library.load() } }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        // Opaque, as the Claude app's: a glass sheet flexes and lights up under any drag inside it,
        // so swiping the photos sideways rocked it up and down.
        .presentationBackground(InterfaceStyle.background)
    }

    @ViewBuilder private var sessionRows: some View {
        if let reportedMode {
            LabeledContent("执行模式", value: reportedMode)
        } else if let mode {
            NavigationLink {
                PermissionPicker(title: mode.title, rows: mode.rows, selected: mode.selected, note: mode.note,
                                 error: mode.error, busy: mode.busy, onChoose: mode.choose)
            } label: {
                let current = mode.rows.first { $0.id == mode.selected }
                LabeledContent {
                    Text(current?.title ?? "")
                } label: {
                    Label {
                        Text("权限")
                    } icon: {
                        Image(systemName: current?.symbol ?? "hand.raised")
                            .foregroundStyle(current?.tint ?? .primary)
                    }
                }
            }
        }
        if let reportedModel {
            LabeledContent {
                Text(reportedModel).lineLimit(1)
            } label: {
                Label("模型", systemImage: "cpu")
            }
        } else if let model {
            NavigationLink {
                ModelPicker(model: model)
            } label: {
                LabeledContent {
                    Text(model.title).lineLimit(1)
                } label: {
                    Label("模型", systemImage: "cpu")
                }
            }
        }
    }
}

/// Which model the session runs, from the Agent's own list: each with what the Agent says of it,
/// the current one checked. The reasoning efforts the model takes sit on top, in one segmented row,
/// so they show without scrolling past the models (the sheet opens at half height). Pushed from
/// "+"'s sheet, and goes back to it once a model choice takes; a model that takes efforts keeps the
/// page for one, and an effort is set in place.
struct ModelPicker: View {
    @Environment(\.dismiss) private var dismiss
    let model: ComposerAddSheet.Model
    private var takesEffort: Bool { model.chooseEffort != nil && !model.efforts.isEmpty }

    var body: some View {
        List {
            if takesEffort, let chooseEffort = model.chooseEffort {
                Section {
                    Picker("推理强度", selection: Binding(get: { model.effortSelected ?? "" }, set: { level in
                        Task { _ = await chooseEffort(level) }
                    })) {
                        if model.unchosenEffort { Text("默认").tag("") }
                        ForEach(model.efforts, id: \.self) { Text(EffortLevel.name($0)).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .disabled(model.busy)
                } header: {
                    Text("推理强度")
                } footer: {
                    footer
                }
            }
            Section {
                if let rows = model.rows {
                    ForEach(rows) { row in
                        Button { take(row.id) } label: { label(row) }
                            .disabled(model.busy)
                            .accessibilityAddTraits(row.id == model.selected ? .isSelected : [])
                    }
                } else {
                    HStack(spacing: 8) { ProgressView(); Text("正在读取模型…").foregroundStyle(.secondary) }
                }
            } header: {
                if takesEffort { Text("模型") }
            } footer: {
                if !takesEffort { footer }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("选择模型").navigationBarTitleDisplayMode(.inline)
        // Until the Host has read them, ask again each second; the list replaces this view's rows.
        .task(id: model.rows == nil) {
            while model.rows == nil, !Task.isCancelled {
                await model.load()
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    /// Why a choice did not take, and when one takes effect; under the first section, in view.
    private var footer: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let error = model.error {
                Label(error, systemImage: "exclamationmark.circle")
                    .foregroundStyle(InterfaceStyle.failure)
            }
            if let note = model.note { Text(note) }
        }
    }

    private func take(_ id: String) {
        // A model that takes efforts keeps the list for one.
        let stays = model.chooseEffort != nil && model.rows?.first { $0.id == id }?.efforts.isEmpty == false
        Task { if await model.choose(id), !stays { dismiss() } }
    }

    private func label(_ row: ModelChoice) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name).font(.body).foregroundStyle(Color.primary)
                if !row.detail.isEmpty {
                    Text(row.detail).font(.subheadline).foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 0)
            if row.id == model.selected {
                Image(systemName: "checkmark").font(.body.weight(.semibold)).accessibilityHidden(true)
            }
        }
        .frame(minHeight: 44)
        .contentShape(Rectangle())
    }
}
