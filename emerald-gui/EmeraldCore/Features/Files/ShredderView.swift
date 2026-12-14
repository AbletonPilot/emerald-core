import SwiftUI
import UniformTypeIdentifiers
import EmeraldRustFFI

// MARK: - ShredderView

/// File deletion with an optional multi-pass overwrite mode. APFS copy-on-write
/// and SSD wear leveling mean overwrite passes cannot attest erasure of every
/// physical copy.
struct ShredderView: View {

    // MARK: - State

    @StateObject private var viewModel: ShredderViewModel
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    init(viewModel: ShredderViewModel = ShredderViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: ShredderViewModel.FlowState { viewModel.flowState }
    private var queuedFiles: [ShredderViewModel.QueuedFile] { viewModel.queuedFiles }
    private var securityLevel: ShredderViewModel.SecurityLevel { viewModel.securityLevel }
    private var deletionMode: FfiDeletionMode { viewModel.deletionMode }
    private var totalSize: UInt64 { viewModel.totalSize }

    // MARK: - Body

    var body: some View {
        VStack(spacing: 0) {
            switch flowState {
            case .idle:
                idleView
            case .ready:
                readyView
            case .shredding:
                shreddingView
            case .completed(let filesShredded, let errors):
                completedView(filesShredded: filesShredded, errors: errors)
            case .error(let message):
                errorView(message)
            }
        }
        .navigationTitle(String(localized: "shredder.title"))
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onDisappear {
            viewModel.onDisappear()
        }
    }

    // MARK: - Idle View

    private var idleView: some View {
        VStack(spacing: 24) {
            Spacer()

            VStack(spacing: 16) {
                Image(systemName: "scissors")
                    .font(.system(size: 48))
                    .foregroundStyle(Theme.files)

                Text(String(localized: "shredder.title"))
                    .font(.title2.bold())

                Text(String(localized: "shredder.subtitle"))
                    .font(.subheadline)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
            }

            // Drop zone
            dropZone
                .padding(.horizontal, 40)

            // Info rows
            VStack(alignment: .leading, spacing: 12) {
                infoRow(
                    icon: "lock.doc.fill",
                    color: .blue,
                    title: String(localized: "shredder.info.permanent.title"),
                    description: String(localized: "shredder.info.permanent.description")
                )
                infoRow(
                    icon: "shield.checkered",
                    color: .orange,
                    title: String(localized: "shredder.info.overwrite.title"),
                    description: String(localized: "shredder.info.overwrite.description")
                )
                infoRow(
                    icon: "exclamationmark.triangle.fill",
                    color: .red,
                    title: String(localized: "shredder.info.limit.title"),
                    description: String(localized: "shredder.info.limit.description")
                )
            }
            .padding(20)
            .background(Theme.surfaceSecondary.opacity(0.5))
            .clipShape(RoundedRectangle(cornerRadius: 12))
            .padding(.horizontal, 40)

            Spacer()
        }
    }

    // MARK: - Ready View

    private var readyView: some View {
        VStack(spacing: 0) {
            // APFS/SSD Warning Banner
            if viewModel.showAPFSWarning {
                apfsWarningBanner
                    .padding(.horizontal, 16)
                    .padding(.top, 10)
            }

            // Drop zone (compact)
            dropZone
                .frame(height: 100)
                .padding(.horizontal, 16)
                .padding(.top, 10)

            Divider()
                .padding(.top, 10)

            deletionModePicker
                .padding(.horizontal, 16)
                .padding(.vertical, 10)

            if deletionMode == .secureDelete {
                Divider()
                securityPicker
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
            }

            Divider()

            // Summary bar
            summaryBar
                .padding(.horizontal, 16)
                .padding(.vertical, 10)

            Divider()

            // File list
            fileListView

            Divider()

            // Shred button bar
            shredButtonBar
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
        }
        .confirmationDialog(
            String(format: String(localized: "shredder.confirm.title"), viewModel.confirmationCount),
            isPresented: Binding(
                get: { viewModel.showConfirmation },
                set: { viewModel.confirmationPresentationChanged($0) }
            ),
            titleVisibility: .visible
        ) {
            Button(String(format: String(localized: "shredder.confirm.shred"), viewModel.confirmationCount), role: .destructive) {
                viewModel.executeShred()
            }
            Button(String(localized: "Cancel"), role: .cancel) {
                viewModel.cancelConfirmation()
            }
        } message: {
            Text(confirmationMessage)
        }
    }

    // MARK: - Drop Zone

    private var dropZone: some View {
        ZStack {
            RoundedRectangle(cornerRadius: Theme.DropZone.cornerRadius)
                .strokeBorder(
                    viewModel.isDragTargeted ? Theme.files : Color.secondary.opacity(0.4),
                    style: StrokeStyle(lineWidth: Theme.DropZone.lineWidth, dash: Theme.DropZone.dash)
                )
                .background(
                    RoundedRectangle(cornerRadius: Theme.DropZone.cornerRadius)
                        .fill(viewModel.isDragTargeted ? Theme.files.opacity(0.1) : Color.clear)
                )

            VStack(spacing: 8) {
                Image(systemName: viewModel.isDragTargeted ? "arrow.down.doc.fill" : "arrow.down.doc")
                    .font(.system(size: flowState == .idle ? 32 : 20))
                    .foregroundStyle(viewModel.isDragTargeted ? Theme.files : .secondary)

                if flowState == .idle {
                    Text(String(localized: "shredder.dropzone.title"))
                        .font(.headline)
                        .foregroundStyle(viewModel.isDragTargeted ? Theme.files : .secondary)
                    Text(String(localized: "shredder.dropzone.or"))
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                    Button(String(localized: "shredder.dropzone.browse")) {
                        openFilePicker()
                    }
                    .buttonStyle(.bordered)
                } else {
                    Text(String(localized: "shredder.dropzone.more"))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
            }
        }
        .frame(minHeight: flowState == .idle ? 180 : 80)
        .onDrop(of: [.fileURL], isTargeted: $viewModel.isDragTargeted) { providers in
            handleDrop(providers)
        }
        .accessibilityLabel(String(localized: "shredder.dropzone.a11y"))
        .accessibilityHint("Drop files here or use Browse Files button")
    }

    // MARK: - APFS Warning Banner

    private var apfsWarningBanner: some View {
        HStack(spacing: 10) {
            Image(systemName: "info.circle.fill")
                .foregroundStyle(.orange)

            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: "shredder.apfs.title"))
                    .font(.caption.bold())
                Text(String(localized: "shredder.apfs.desc"))
                    .font(.caption2)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.dismissAPFSWarning() }
            } label: {
                Image(systemName: "xmark")
                    .font(.caption2)
                    .foregroundStyle(Theme.textSecondary)
            }
            .buttonStyle(.plain)
        }
        .padding(10)
        .background(Color.orange.opacity(0.1))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }

    // MARK: - Security Picker

    private var deletionModePicker: some View {
        Picker(String(localized: "shredder.deletionMode"), selection: $viewModel.deletionMode) {
            Text(FfiDeletionMode.permanentDelete.deletionTitle)
                .tag(FfiDeletionMode.permanentDelete)
            Text(FfiDeletionMode.secureDelete.deletionTitle)
                .tag(FfiDeletionMode.secureDelete)
        }
        .pickerStyle(.segmented)
    }

    private var securityPicker: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(String(localized: "shredder.securityLevel"))
                .font(.subheadline.bold())

            HStack(spacing: 8) {
                ForEach(ShredderViewModel.SecurityLevel.allCases) { level in
                    Button {
                        withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.securityLevel = level }
                    } label: {
                        VStack(spacing: 4) {
                            Image(systemName: level.icon)
                                .font(.title3)
                            Text(level.displayName)
                                .font(.caption2.bold())
                            Text(String(format: String(localized: "shredder.passes"), Int(level.passes)))
                                .font(.system(size: 9))
                                .foregroundStyle(Theme.textSecondary)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 8)
                        .background(
                            securityLevel == level
                            ? level.color.opacity(0.15)
                            : Theme.surfaceSecondary.opacity(0.5)
                        )
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8)
                                .stroke(securityLevel == level ? level.color : Color.clear, lineWidth: 1.5)
                        )
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(securityLevel == level ? level.color : .secondary)
                    .accessibilityLabel(String(format: String(localized: "shredder.level.a11y"), level.displayName))
                    .accessibilityHint(level.localizedDescription)
                }
            }

            Text(securityLevel.localizedDescription)
                .font(.caption)
                .foregroundStyle(Theme.textSecondary)
                .transition(.opacity)
                .id(securityLevel)
        }
    }

    private var confirmationMessage: String {
        if viewModel.confirmationDeletionMode == .secureDelete {
            return String(
                format: String(localized: "shredder.confirm.secure.message"),
                viewModel.confirmationCount,
                Self.formatBytes(viewModel.confirmationTotalSize),
                Int(viewModel.confirmationPasses)
            )
        }
        return String(
            format: String(localized: "shredder.confirm.permanent.message"),
            viewModel.confirmationCount,
            Self.formatBytes(viewModel.confirmationTotalSize)
        )
    }


    // MARK: - Summary Bar

    private var summaryBar: some View {
        HStack(spacing: 16) {
            summaryPill(
                label: String(localized: "shredder.summary.files"),
                value: "\(queuedFiles.count)",
                icon: "doc.fill"
            )
            summaryPill(
                label: String(localized: "shredder.summary.totalSize"),
                value: Self.formatBytes(totalSize),
                icon: "internaldrive.fill"
            )
            if deletionMode == .secureDelete {
                summaryPill(
                    label: String(localized: "shredder.summary.passes"),
                    value: "\(securityLevel.passes)",
                    icon: securityLevel.icon
                )
                summaryPill(
                    label: String(localized: "shredder.summary.security"),
                    value: securityLevel.displayName,
                    icon: "lock.fill"
                )
            }

            Spacer()
        }
    }

    private func summaryPill(label: String, value: String, icon: String) -> some View {
        SummaryPill(label: label, value: value, icon: icon)
    }

    // MARK: - File List

    private var fileListView: some View {
        ScrollView {
            LazyVStack(spacing: 1) {
                // Header
                HStack {
                    Text(String(format: String(localized: "shredder.filesQueued"), queuedFiles.count))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)

                    Spacer()

                    Button(String(localized: "shredder.removeAll")) {
                        withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.clearAll() }
                    }
                    .font(.caption)
                    .foregroundStyle(.red)
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)

                ForEach(queuedFiles) { file in
                    ShredFileRow(
                        file: file,
                        totalSize: totalSize,
                        onRemove: {
                            withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.removeFile(file) }
                        },
                        onReveal: { revealInFinder(file) }
                    )
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
        }
    }

    // MARK: - Shred Button Bar

    private var shredButtonBar: some View {
        HStack(spacing: 16) {
            // Clear button
            Button(String(localized: "shredder.clearAll")) {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.clearAll() }
            }
            .buttonStyle(.bordered)
            .foregroundStyle(Theme.textSecondary)

            Spacer()

            // Shred button
            Button(role: .destructive) {
                Task { await viewModel.requestShred() }
            } label: {
                Label(
                    String(format: String(localized: "shredder.confirm.shred"), queuedFiles.count),
                    systemImage: "scissors"
                )
                .font(.headline)
                .frame(minWidth: 200, minHeight: 40)
            }
            .buttonStyle(.borderedProminent)
            .tint(.red)
            .disabled(queuedFiles.isEmpty)
            .accessibilityLabel(String(format: String(localized: "shredder.a11y.shred"), queuedFiles.count, Self.formatBytes(totalSize)))
        }
    }

    // MARK: - Shredding View

    private var shreddingView: some View {
        VStack(spacing: 24) {
            Spacer()

            // Animated shredding icon
            ZStack {
                Circle()
                    .fill(Color.red.opacity(0.1))
                    .frame(width: 120, height: 120)

                Image(systemName: "scissors")
                    .font(.system(size: 48))
                    .foregroundStyle(.red)
                    .symbolEffect(.pulse, isActive: true)
            }

            Text(String(localized: "shredder.shredding.title"))
                .font(.title2.bold())

            if viewModel.operationDeletionMode == .secureDelete {
                Text(String(format: String(localized: "shredder.shredding.detail"), Int(viewModel.operationPasses), viewModel.operationSecurityLevel.displayName))
                    .font(.subheadline)
                    .foregroundStyle(Theme.textSecondary)
            }

            ProgressView()
                .scaleEffect(1.3)

            VStack(spacing: 4) {
                Text(String(format: String(localized: "shredder.filesSize"), queuedFiles.count, Self.formatBytes(totalSize)))
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                Text(String(localized: "shredder.shredding.warning"))
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }

            Button(String(localized: "shredder.cancelShredding")) {
                viewModel.cancelShred()
            }
            .buttonStyle(.bordered)
            .foregroundStyle(Theme.textSecondary)

            Spacer()
        }
    }

    // MARK: - Completed View

    private func completedView(filesShredded: UInt64, errors: [String]) -> some View {
        VStack(spacing: 24) {
            Spacer()

            // Success/partial icon
            ZStack {
                Circle()
                    .fill(errors.isEmpty ? Color.green.opacity(0.1) : Color.orange.opacity(0.1))
                    .frame(width: 120, height: 120)

                Image(systemName: errors.isEmpty ? "checkmark.shield.fill" : "exclamationmark.shield.fill")
                    .font(.system(size: 48))
                    .foregroundStyle(errors.isEmpty ? .green : .orange)
            }

            Text(String(localized: errors.isEmpty ? "shredder.completed.title" : "shredder.completed.titleErrors"))
                .font(.title2.bold())

            Text(String(format: String(localized: "shredder.completed.destroyed"), Int(filesShredded)))
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)

            // Result details
            VStack(spacing: 12) {
                resultRow(
                    icon: "checkmark.circle.fill",
                    color: .green,
                    label: String(localized: "shredder.result.filesShredded"),
                    value: "\(filesShredded)"
                )
                if viewModel.operationDeletionMode == .secureDelete {
                    resultRow(
                        icon: viewModel.operationSecurityLevel.icon,
                        color: viewModel.operationSecurityLevel.color,
                        label: String(localized: "shredder.result.securityLevel"),
                        value: String(format: String(localized: "shredder.result.securityValue"), viewModel.operationSecurityLevel.displayName, Int(viewModel.operationPasses))
                    )
                }

                if !errors.isEmpty {
                    Divider()
                    VStack(alignment: .leading, spacing: 4) {
                        Label(String(format: String(localized: "shredder.errors.count"), errors.count), systemImage: "xmark.circle.fill")
                            .font(.caption.bold())
                            .foregroundStyle(.red)
                        ForEach(errors, id: \.self) { error in
                            Text("• \(error)")
                                .font(.caption2)
                                .foregroundStyle(Theme.textSecondary)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(20)
            .background(Theme.surfaceSecondary.opacity(0.5))
            .clipShape(RoundedRectangle(cornerRadius: 12))
            .padding(.horizontal, 40)

            Button(String(localized: "shredder.shredMore")) {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.restartFlow() }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.files)

            Spacer()
        }
    }

    private func resultRow(icon: String, color: Color, label: String, value: String) -> some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(color)
                .frame(width: 28)
            Text(label)
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)
            Spacer()
            Text(value)
                .font(.subheadline.bold())
        }
    }

    // MARK: - Error View

    private func errorView(_ message: String) -> some View {
        VStack(spacing: 16) {
            Spacer()
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 40))
                .foregroundStyle(.red)
            Text(String(localized: "shredder.failed"))
                .font(.headline)
            Text(message)
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 40)
            Button(String(localized: "common.tryAgain")) {
                withMotionAwareAnimation(reduceMotion: reduceMotion) {
                    viewModel.flowState = queuedFiles.isEmpty ? .idle : .ready
                }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.files)
            Spacer()
        }
    }

    // MARK: - Info Row

    private func infoRow(icon: String, color: Color, title: String, description: String) -> some View {
        InfoRow(icon: icon, color: color, title: title, description: description)
    }

    // MARK: - AppKit-bound actions

    private func openFilePicker() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.message = "Select files to securely shred"
        panel.prompt = "Add to Shredder"

        guard panel.runModal() == .OK else { return }

        withMotionAwareAnimation(reduceMotion: reduceMotion) { _ = viewModel.addFiles(from: panel.urls) }
    }

    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        var handled = false
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { data, error in
                    if let error {
                        DispatchQueue.main.async {
                            viewModel.flowState = .error("Failed to load dropped file: \(error.emeraldUserMessage)")
                        }
                        return
                    }
                    guard let data = data as? Data,
                          let url = URL(dataRepresentation: data, relativeTo: nil) else { return }
                    DispatchQueue.main.async {
                        withMotionAwareAnimation(reduceMotion: reduceMotion) { _ = viewModel.addFiles(from: [url]) }
                    }
                }
                handled = true
            }
        }
        return handled
    }

    private func revealInFinder(_ file: ShredderViewModel.QueuedFile) {
        NSWorkspace.shared.activateFileViewerSelecting([file.url])
    }

    // MARK: - View-side formatting helpers
    //
    // Static wrappers so existing monolith tests (`ShredderView.formatBytes`,
    // `ShredderView.fileName`, `ShredderView.fileIcon`) keep compiling.

    static func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }

    static func fileName(for path: String) -> String {
        (path as NSString).lastPathComponent
    }

    static func fileIcon(for path: String) -> String {
        FileIconMapper.icon(for: path)
    }
}

// MARK: - SecurityLevel SwiftUI integration

/// `Color` lives in SwiftUI, so the per-level accent color is wired
/// up here rather than on the VM enum — keeps `ShredderViewModel` from
/// having to import SwiftUI for what is fundamentally a presentation
/// detail.
extension ShredderViewModel.SecurityLevel {
    var color: Color {
        switch self {
        case .quick:    return .green
        case .standard: return .blue
        case .military: return .orange
        case .paranoid: return .red
        }
    }
}
