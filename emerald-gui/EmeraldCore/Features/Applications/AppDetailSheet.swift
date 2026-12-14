import SwiftUI
import EmeraldRustFFI

/// Modal detail sheet for a single installed application.
///
/// Renders the metadata the row hides (bundle ID, safe location label,
/// version, size, source) and exposes the four CleanMyMac-equivalent
/// actions: Open, Reveal in Finder, Update (when available), Uninstall.
///
/// The sheet is presentation-only — it does not own the uninstall or update
/// flow. Both routes call back to the parent through `onUninstall` /
/// `onUpdate` so the caller can route through its existing confirmation
/// pipeline (e.g. ``UninstallerViewModel``).
struct AppDetailSheet: View {

    // MARK: - Inputs

    let app: FfiInstalledApp
    /// Update availability. `nil` ⇒ no update for this bundle.
    let updateInfo: FfiUpdatableApp?
    var isRunning: Bool = false
    /// Whether an uninstall is currently in progress for this bundle.
    let isUninstalling: Bool
    /// Whether an update is currently in progress for this bundle.
    let isUpdating: Bool
    let onUpdate: () -> Void
    let onUninstall: () -> Void
    var allowsUninstall: Bool = true
    var onRevealInFinder: (() -> Void)? = nil
    var allowsOpen: Bool = true
    var relatedScanViewModel: ApplicationsViewModel? = nil

    @Environment(\.dismiss) private var dismiss
    @Environment(AppState.self) private var appState

    @State private var installDate: Date?

    // MARK: - Body

    var body: some View {
        let presentedConfirmationID = relatedScanViewModel?.relatedTrashConfirmation?.confirmationId
        VStack(spacing: 0) {
            header
            Divider()
            if let relatedScanViewModel, relatedScanViewModel.isReviewingRelatedData {
                ApplicationRelatedReviewView(app: .installed(app), vm: relatedScanViewModel)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                        if let relatedScanViewModel {
                            ApplicationRelatedScanSection(app: .installed(app), vm: relatedScanViewModel)
                        }
                        if let updateInfo {
                            updateBanner(updateInfo)
                        }
                        actionRow
                        metadataSection
                    }
                    .padding(Theme.Spacing.xl)
                }
            }
            Divider()
            footer
        }
        .frame(minWidth: 520, minHeight: 460)
        .task { await loadInstallDate() }
        .onChange(of: appState.folderAccessGrants, initial: true) { _, grants in
            let valid = Set(grants.filter { $0.state == .granted }.map(\.id))
            relatedScanViewModel?.invalidateRelatedScanIfGrantMissing(valid)
        }
        .onExitCommand {
            guard relatedScanViewModel?.relatedTrashConfirmation == nil else { return }
            if relatedScanViewModel?.isReviewingRelatedData == true {
                relatedScanViewModel?.cancelRelatedReview()
            } else {
                dismiss()
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(format: String(localized: "appDetail.a11y.title"), app.name))
        .sheet(isPresented: Binding(
            get: { relatedScanViewModel?.relatedTrashConfirmation != nil },
            set: { if !$0, let id = presentedConfirmationID { relatedScanViewModel?.cancelRelatedTrashConfirmation(confirmationID: id) } }
        )) {
            if let relatedScanViewModel,
               let confirmation = relatedScanViewModel.relatedTrashConfirmation {
                ApplicationRelatedTrashConfirmationView(
                    app: .installed(app), confirmation: confirmation,
                    cancel: { relatedScanViewModel.cancelRelatedTrashConfirmation(confirmationID: confirmation.confirmationId) },
                    move: {
                        Task { await relatedScanViewModel.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: confirmation.confirmationId) }
                    }
                )
            }
        }
    }

    // MARK: - Header

    private var header: some View {
        HStack(spacing: Theme.Spacing.md) {
            appIcon
            VStack(alignment: .leading, spacing: 4) {
                Text(app.name)
                    .font(Theme.Font.sectionHeader)
                    .lineLimit(2)
                HStack(spacing: Theme.Spacing.xs) {
                    if !app.version.isEmpty {
                        Text("v\(app.version)")
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                    }
                    if app.isAppStore {
                        appStoreBadge
                    }
                    if updateInfo != nil {
                        updatePill
                    }
                    if isRunning {
                        runningPill
                    }
                }
            }
            Spacer()
            if let vm = relatedScanViewModel {
                ApplicationRelatedCloseButton(vm: vm, dismiss: { dismiss() })
            } else {
                Button { dismiss() } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 20))
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "appDetail.a11y.close"))
                .accessibilityIdentifier("applications.detail.close")
            }
        }
        .padding(Theme.Spacing.lg)
    }

    private var appIcon: some View {
        AppIconThumbnail(app: app, fallbackTint: Theme.applications)
        .frame(width: 48, height: 48)
        .clipShape(RoundedRectangle(cornerRadius: 10))
        .accessibilityHidden(true)
    }

    private var appStoreBadge: some View {
        HStack(spacing: 2) {
            Image(systemName: "applelogo")
                .font(.system(size: 9))
                .accessibilityHidden(true)
            Text(String(localized: "appDetail.badge.appStore"))
                .font(.system(size: 10, weight: .semibold))
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(Color.blue))
    }

    private var updatePill: some View {
        HStack(spacing: 3) {
            Image(systemName: "arrow.down.circle.fill")
                .font(.system(size: 9))
                .accessibilityHidden(true)
            Text(String(localized: "appDetail.badge.updateAvailable"))
                .font(.system(size: 10, weight: .semibold))
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(Color.orange))
    }

    private var runningPill: some View {
        HStack(spacing: 3) {
            Circle().fill(Theme.success).frame(width: 6, height: 6)
            Text(String(localized: "applications.running", defaultValue: "Running"))
                .font(.system(size: 10, weight: .semibold))
        }
        .foregroundStyle(Theme.success)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(Theme.success.opacity(0.12)))
    }

    // MARK: - Metadata

    private var metadataSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "appDetail.section.details"))
                .font(Theme.Font.sectionHeader)
            VStack(spacing: 0) {
                metadataRow(
                    label: String(localized: "appDetail.field.bundleId"),
                    value: app.bundleId,
                    monospaced: true,
                    selectable: true
                )
                Divider()
                metadataRow(
                    label: String(localized: "appDetail.field.location"),
                    value: app.path,
                    monospaced: true,
                    selectable: true
                )
                Divider()
                if !app.version.isEmpty {
                    metadataRow(
                        label: String(localized: "appDetail.field.version"),
                        value: app.version,
                        monospaced: false,
                        selectable: false
                    )
                    Divider()
                }
                metadataRow(
                    label: String(localized: "appDetail.field.size"),
                    value: app.size.formattedBytes,
                    monospaced: false,
                    selectable: false
                )
                Divider()
                metadataRow(
                    label: String(localized: "appDetail.field.installed"),
                    value: installDateText,
                    monospaced: false,
                    selectable: false
                )
                Divider()
                metadataRow(
                    label: String(localized: "appDetail.field.source"),
                    value: app.isAppStore
                        ? String(localized: "appDetail.source.appStore")
                        : String(localized: "appDetail.source.direct"),
                    monospaced: false,
                    selectable: false
                )
            }
            .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        }
    }

    private func metadataRow(
        label: String,
        value: String,
        monospaced: Bool,
        selectable: Bool
    ) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.md) {
            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .frame(width: 90, alignment: .leading)
            Group {
                if selectable {
                    Text(value)
                        .textSelection(.enabled)
                } else {
                    Text(value)
                }
            }
            .font(monospaced
                ? .system(size: 12, design: .monospaced)
                : Theme.Font.body)
            .foregroundStyle(.primary)
            .lineLimit(2)
            .truncationMode(.middle)
            .help(value)
            Spacer()
            if selectable {
                Button {
                    copy(value)
                } label: {
                    Image(systemName: "doc.on.doc")
                        .font(.system(size: 11))
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
                .help(String(localized: "appDetail.action.copy"))
                .accessibilityLabel(String(format: String(localized: "appDetail.a11y.copyField"), label))
            }
        }
        .padding(.horizontal, Theme.Spacing.md)
        .padding(.vertical, Theme.Spacing.sm)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label): \(value)")
    }

    // MARK: - Update Banner

    private func updateBanner(_ info: FfiUpdatableApp) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: "arrow.down.circle.fill")
                .font(.system(size: 22))
                .foregroundStyle(Theme.warning)
            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: "appDetail.update.title"))
                    .font(Theme.Font.cardTitle)
                Text(String(format: String(localized: "appDetail.update.versions"),
                            info.currentVersion, info.latestVersion, sourceLabel(info.updateSource)))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            Spacer()
        }
        .padding(Theme.Spacing.md)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.warning.opacity(0.10)))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(Theme.warning.opacity(0.25), lineWidth: 1)
        )
    }

    // MARK: - Actions

    @ViewBuilder
    private var actionRow: some View {
        if onRevealInFinder != nil || app.path.hasPrefix("/") || updateInfo != nil || allowsUninstall {
            HStack(spacing: Theme.Spacing.sm) {
                if allowsOpen && app.path.hasPrefix("/") {
                    EmeraldButton(
                        title: String(localized: "appDetail.action.open"),
                        icon: "arrow.up.right.square",
                        style: .secondary,
                        size: .small,
                        action: openApp
                    )
                    .accessibilityHint(String(localized: "appDetail.a11y.openHint"))

                }

                if let onRevealInFinder {
                    EmeraldButton(
                        title: String(localized: "appDetail.action.reveal"),
                        icon: "folder",
                        style: .secondary,
                        size: .small,
                        action: onRevealInFinder
                    )
                    .accessibilityHint(String(localized: "appDetail.a11y.revealHint"))
                    .accessibilityIdentifier("applications.detail.reveal.\(app.inventoryId)")
                } else if app.path.hasPrefix("/") {
                    EmeraldButton(
                        title: String(localized: "appDetail.action.reveal"),
                        icon: "folder",
                        style: .secondary,
                        size: .small,
                        action: revealInFinder
                    )
                    .accessibilityHint(String(localized: "appDetail.a11y.revealHint"))
                }

                if updateInfo != nil {
                    EmeraldButton(
                        title: isUpdating
                            ? String(localized: "appDetail.action.updating")
                            : updateActionTitle,
                        icon: updateInfo?.availability == .officialHandoffRequired
                            ? "arrow.up.forward.app"
                            : "arrow.down.circle",
                        style: .primary,
                        size: .small,
                        action: onUpdate
                    )
                    .disabled(isUpdating || isUninstalling)
                    .accessibilityHint(String(localized: "appDetail.a11y.updateHint"))
                }

                Spacer()

                if allowsUninstall {
                    EmeraldButton(
                        title: isUninstalling
                            ? String(localized: "appDetail.action.uninstalling")
                            : String(localized: "appDetail.action.uninstall"),
                        icon: "trash.fill",
                        style: .destructive,
                        size: .small,
                        action: onUninstall
                    )
                    .disabled(isUpdating || isUninstalling)
                    .accessibilityHint(String(localized: "appDetail.a11y.uninstallHint"))
                }
            }
        }
    }

    private var updateActionTitle: String {
        guard updateInfo?.availability == .officialHandoffRequired else {
            return String(localized: "appDetail.action.update")
        }
        return String(localized: updateInfo?.updateSource == "Mac App Store"
            ? "updater.openAppStore"
            : "updater.useInAppUpdate")
    }

    // MARK: - Footer

    private var footer: some View {
        Group {
            if let relatedScanViewModel, relatedScanViewModel.isReviewingRelatedData {
                ApplicationRelatedReviewActions(inventoryID: app.inventoryId, vm: relatedScanViewModel)
            } else {
                HStack {
                    Text(app.bundleId)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    ApplicationDetailDoneButton(title: String(localized: "appDetail.action.done"),
                                                action: { dismiss() })
                        .accessibilityLabel(String(localized: "appDetail.action.done"))
                        .fixedSize()
                }
            }
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.md)
    }

    // MARK: - Helpers

    private var installDateText: String {
        guard let installDate else {
            return String(localized: "appDetail.installed.unknown")
        }
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .none
        return formatter.string(from: installDate)
    }

    private func sourceLabel(_ source: String) -> String {
        switch source.lowercased() {
        case "brew", "homebrew", "cask":
            return String(localized: "appDetail.update.source.brew")
        case "mas", "appstore", "app_store":
            return String(localized: "appDetail.update.source.mas")
        case "sparkle":
            return String(localized: "appDetail.update.source.sparkle")
        default:
            return source.capitalized
        }
    }

    @MainActor
    private func loadInstallDate() async {
        let path = app.path
        guard path.hasPrefix("/") else { return }
        let date: Date? = await Task.detached(priority: .utility) {
            let attrs = try? FileManager.default.attributesOfItem(atPath: path)
            return attrs?[.creationDate] as? Date
        }.value
        installDate = date
    }

    private func openApp() {
        let url = URL(fileURLWithPath: app.path)
        guard FileManager.default.fileExists(atPath: app.path) else {
            appState.feedback = .error(String(format: String(localized: "appDetail.error.appMissing"), app.name))
            return
        }
        let config = NSWorkspace.OpenConfiguration()
        NSWorkspace.shared.openApplication(at: url, configuration: config) { _, error in
            if let error {
                Task { @MainActor in
                    appState.feedback = .error(error.emeraldUserMessage)
                }
            }
        }
    }

    private func revealInFinder() {
        guard FileManager.default.fileExists(atPath: app.path) else {
            appState.feedback = .error(String(format: String(localized: "appDetail.error.appMissing"), app.name))
            return
        }
        NSWorkspace.shared.selectFile(app.path, inFileViewerRootedAtPath: "")
    }

    private func copy(_ value: String) {
        NSPasteboard.general.clearContents()
        let didCopy = NSPasteboard.general.setString(value, forType: .string)
        appState.feedback = didCopy
            ? .success(String(localized: "appDetail.feedback.copied"))
            : .error(String(localized: "appDetail.feedback.copyFailed"))
    }
}

/// SwiftUI focus preferences alone did not change this sheet's AppKit key view.
/// Give it an explicit safe responder, preserving native keyboard/AX behavior.
struct ApplicationDetailDoneButton: NSViewRepresentable {
    let title: String
    let action: () -> Void

    final class DoneButton: NSButton {
        var onPress: () -> Void = {}
        private weak var initialFocusWindow: NSWindow?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window, initialFocusWindow !== window else { return }
            initialFocusWindow = window
            window.autorecalculatesKeyViewLoop = true
            window.initialFirstResponder = self
            window.makeFirstResponder(self)
            DispatchQueue.main.async { [weak self, weak window] in
                guard let self, let window, self.window === window else { return }
                window.recalculateKeyViewLoop()
            }
        }
        @objc func performDone() { onPress() }
    }

    func makeNSView(context: Context) -> DoneButton {
        let button = DoneButton()
        button.bezelStyle = .rounded
        button.keyEquivalent = "\r"
        button.target = button
        button.action = #selector(DoneButton.performDone)
        button.setAccessibilityIdentifier("applications.detail.done")
        return button
    }

    func updateNSView(_ button: DoneButton, context: Context) {
        button.title = title
        button.onPress = action
    }
}

/// Grant-bound inspection and receipt presentation. Mutation remains behind
/// the separate frozen review and confirmation flow.
/// Presentation identity only. Historical observations are never fake installed
/// apps and are never passed to the live icon/Finder resolver.
private enum RelatedDataSubject {
    case installed(FfiInstalledApp)
    case historical(FfiApplicationOwnerObservation)
    var inventoryId: String {
        switch self { case .installed(let app): app.inventoryId; case .historical(let owner): owner.ownerId }
    }
    var name: String {
        switch self { case .installed(let app): app.name; case .historical(let owner): owner.name }
    }
    @ViewBuilder var icon: some View {
        switch self {
        case .installed(let app): AppIconThumbnail(app: app, fallbackTint: Theme.applications)
        case .historical: Image(systemName: "clock.arrow.circlepath").font(.largeTitle).foregroundStyle(Theme.applications)
        }
    }
}

struct HistoricalApplicationDataSheet: View {
    let owner: FfiApplicationOwnerObservation
    @ObservedObject var vm: ApplicationsViewModel
    @Environment(\.dismiss) private var dismiss
    @Environment(AppState.self) private var appState

    var body: some View {
        let presentedConfirmationID = vm.relatedTrashConfirmation?.confirmationId
        VStack(spacing: 0) {
            HStack(spacing: Theme.Spacing.md) {
                RelatedDataSubject.historical(owner).icon.frame(width: 48, height: 48)
                    .accessibilityHidden(true)
                VStack(alignment: .leading) {
                    Text(owner.name).font(Theme.Font.sectionHeader).lineLimit(2)
                    Text(owner.bundleId).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                }
                Spacer()
            }.padding(Theme.Spacing.lg)
            Text(String(localized: "applications.historical.explanation"))
                .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, Theme.Spacing.lg).padding(.bottom, Theme.Spacing.md)
            Divider()
            if vm.isReviewingRelatedData {
                ApplicationRelatedReviewView(app: .historical(owner), vm: vm)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                        Text(owner.presence.observationDescription).font(Theme.Font.caption)
                        ApplicationRelatedScanSection(app: .historical(owner), vm: vm)
                    }.padding(Theme.Spacing.lg)
                }
            }
            Divider()
            if vm.isReviewingRelatedData {
                ApplicationRelatedReviewActions(inventoryID: owner.ownerId, vm: vm)
                    .padding(Theme.Spacing.lg)
            } else {
                HStack {
                    Spacer()
                    ApplicationDetailDoneButton(title: String(localized: "appDetail.action.done"), action: close)
                        .accessibilityLabel(String(localized: "appDetail.action.done"))
                        .fixedSize()
                }.padding(Theme.Spacing.lg)
            }
        }
        .frame(minWidth: 560, minHeight: 480)
        .onChange(of: appState.folderAccessGrants, initial: true) { _, grants in
            let valid = Set(grants.filter { $0.state == .granted }.map(\.id))
            vm.invalidateRelatedScanIfGrantMissing(valid)
        }
        .onExitCommand {
            guard vm.relatedTrashConfirmation == nil else { return }
            if vm.isReviewingRelatedData { vm.cancelRelatedReview() } else { close() }
        }
        .onDisappear { vm.dismissHistoricalData() }
        .sheet(isPresented: Binding(
            get: { vm.relatedTrashConfirmation != nil },
            set: { if !$0, let id = presentedConfirmationID { vm.cancelRelatedTrashConfirmation(confirmationID: id) } }
        )) {
            if let confirmation = vm.relatedTrashConfirmation {
                ApplicationRelatedTrashConfirmationView(app: .historical(owner), confirmation: confirmation,
                    cancel: { vm.cancelRelatedTrashConfirmation(confirmationID: confirmation.confirmationId) },
                    move: { Task { await vm.moveConfirmedRelatedFilesToTrash(inventoryID: owner.ownerId, confirmationID: confirmation.confirmationId) } })
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.historical.detail")
    }
    private func close() { vm.dismissHistoricalData(); dismiss() }
}

/// Observe the existing VM so the accessible action changes with Review/Detail,
/// even when the sheet's otherwise unchanged header is reused by SwiftUI.
private struct ApplicationRelatedCloseButton: View {
    @ObservedObject var vm: ApplicationsViewModel
    let dismiss: () -> Void

    var body: some View {
        Button {
            if vm.isReviewingRelatedData { vm.cancelRelatedReview() }
            else { dismiss() }
        } label: {
            Image(systemName: "xmark.circle.fill")
                .font(.system(size: 20))
                .foregroundStyle(.tertiary)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(vm.isReviewingRelatedData
                            ? String(localized: "applications.related.review.back")
                            : String(localized: "appDetail.a11y.close"))
        .accessibilityIdentifier("applications.detail.close")
    }
}

private struct ApplicationRelatedReviewActions: View {
    let inventoryID: String
    @ObservedObject var vm: ApplicationsViewModel
    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            VStack(alignment: .leading, spacing: 2) {
                Text(String(format: String(localized: "applications.related.review.selected"),
                            vm.relatedReviewSelectedIDs.count, vm.relatedReviewSelectedLogicalSize.formattedBytes))
                    .font(Theme.Font.body)
                Text(String(localized: "applications.related.review.noChanges"))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
            }
            Spacer(minLength: Theme.Spacing.sm)
            Button(String(localized: "applications.related.review.back")) { vm.cancelRelatedReview() }
                .keyboardShortcut(.cancelAction)
                .accessibilityIdentifier("applications.related.review.cancel")
            Button(String(localized: "applications.related.review.prepare")) {
                Task { await vm.beginRelatedTrashConfirmation(inventoryID: inventoryID) }
            }
            .buttonStyle(.borderedProminent)
            .accessibilityIdentifier("applications.related.review.prepare")
            .disabled(vm.relatedReviewSelectedIDs.isEmpty || vm.relatedScan?.status != .completed
                      || vm.isPreparingRelatedTrash || vm.isMovingRelatedTrash)
        }
    }
}

private struct ApplicationRelatedScanSection: View {
    let app: RelatedDataSubject
    @ObservedObject var vm: ApplicationsViewModel
    @Environment(AppState.self) private var appState
    @State private var isPicking = false
    @State private var pickerCancelled = false
    @State private var pickerFailure: AccessState?
    @State private var rejection: String?

    /// The Library folder: the home grant's, or a saved Library grant. No other folder is asked for.
    private var libraryGrant: FolderAccessGrant? {
        appState.libraryGrant(accepting: .production())
    }

    private var shownResult: FfiApplicationRelatedScanResult? {
        guard let result = vm.relatedScan, result.appInventoryId == app.inventoryId, libraryGrant != nil else {
            return nil
        }
        return result
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "applications.related.title"))
                .font(Theme.Font.sectionHeader)
            Text(String(localized: "applications.related.explanation"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            // The one scan that reads other apps' containers: only this app's, said before it starts.
            Label(String(localized: "applications.related.otherAppsNotice"), systemImage: "info.circle")
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("applications.related.otherAppsNotice")

            // Once there is a result, scanning again is its result bar's.
            if shownResult == nil {
                Button(libraryGrant == nil
                       ? String(localized: "applications.related.allowLibrary")
                       : String(localized: "applications.related.scan")) {
                    Task { await scanLibrary() }
                }
                .buttonStyle(.borderedProminent)
                .disabled(isPicking || vm.isScanningRelatedData)
                .accessibilityIdentifier("applications.related.scan.\(app.inventoryId)")
            }

            Text(String(format: String(localized: libraryGrant == nil
                                       ? "applications.related.libraryNeeded" : "applications.related.inLibrary"),
                        "~/Library"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("applications.related.location")
            if pickerCancelled {
                Text(String(localized: "applications.related.pickerCancelled"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            if let pickerFailure {
                Label(accessRequestMessage(pickerFailure), systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.warning)
            }
            if let rejection {
                Label(rejection, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.warning)
            }
            if vm.isScanningRelatedData {
                HStack(spacing: Theme.Spacing.sm) {
                    ProgressView()
                    Text(String(localized: "applications.related.scanning"))
                    Button(String(localized: "applications.related.cancelScan")) {
                        vm.cancelRelatedScan()
                    }
                    .buttonStyle(.borderless)
                }
                .accessibilityIdentifier("applications.related.scanning")
            }
            if let failure = vm.relatedScanFailure {
                Label(scanFailureMessage(failure), systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.warning)
                    .accessibilityIdentifier("applications.related.failure")
            }
            if vm.relatedTrashFailure {
                Label(String(localized: "applications.related.trash.selectionChanged"), systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.warning)
            }
            if vm.isMovingRelatedTrash {
                ProgressView(String(localized: "applications.related.trash.moving"))
            }
            if let receipt = vm.relatedTrashResult {
                ApplicationRelatedTrashResultView(result: receipt)
            }
            if let result = shownResult {
                resultView(result)
            }
        }
        .padding(Theme.Spacing.md)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        .onChange(of: appState.folderAccessGrants, initial: true) { _, grants in
            let valid = Set(grants.filter { $0.state == .granted }.map(\.id))
            vm.invalidateRelatedScanIfGrantMissing(valid)
        }
    }

    /// Scans the Library at once when it is allowed; otherwise asks for it once, in a panel opened there.
    private func scanLibrary() async {
        guard !isPicking, vm.relatedSubjectID == app.inventoryId else { return }
        pickerCancelled = false
        pickerFailure = nil
        rejection = nil
        if let libraryGrant {
            await runScan(grantID: libraryGrant.id)
            return
        }
        isPicking = true
        let request = await appState.requestLibraryAccess(accepting: .production())
        isPicking = false
        switch request {
        case .granted(let grant):
            vm.invalidateRelatedScan()
            await runScan(grantID: grant.id)
        case .cancelled:
            pickerCancelled = true
        case .rejected(let message):
            rejection = message
        case .failed(let state):
            pickerFailure = state
        }
    }

    private func runScan(grantID: String) async {
        pickerCancelled = false
        pickerFailure = nil
        do {
            try await vm.scanRelatedData(
                inventoryID: app.inventoryId,
                grantID: grantID,
                cancelToken: CancellationToken()
            )
        } catch {
            // The VM publishes a typed, path-free failure for presentation.
        }
    }

    /// What was found, in one line; reviewing it is the one thing to do. A scan that did not read
    /// every place says so in grey, and the places it could not read are under Details.
    private func resultView(_ result: FfiApplicationRelatedScanResult) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Divider()
            ResultSummary(
                tone: result.files.isEmpty && result.status == .completed ? .calm : .neutral,
                conclusion: result.files.isEmpty
                    ? String(localized: result.status == .completed
                             ? "applications.related.empty" : "applications.related.emptyIncomplete")
                    : String(format: String(localized: "applications.related.summary"),
                             result.files.count, ApplicationRelatedSize.text(result.files)),
                note: result.status == .completed ? nil : resultStatus(result.status),
                nextStep: result.files.isEmpty ? String(localized: "result.nothingToDo") : nil,
                identifier: "applications.related.result",
                hasDetails: !result.issues.isEmpty
            ) {
                ForEach(result.issues.indices, id: \.self) { index in
                    let issue = result.issues[index]
                    ResultDetailLine(text: "\(Self.locationLabel(issue.locationLabel)) · \(Self.accessLabel(issue.access))")
                }
            }
            ResultBar(
                tool: "applications.related",
                status: result.files.isEmpty
                    ? String(localized: "result.nothingToDo")
                    : String(format: String(localized: "applications.related.summary"),
                             result.files.count, ApplicationRelatedSize.text(result.files)),
                sameSettings: { Task { await scanLibrary() } },
                changeSettings: { vm.invalidateRelatedScan() },
                isRescanDisabled: isPicking || vm.isScanningRelatedData,
                primary: result.files.isEmpty ? nil
                    : ResultAction(title: String(localized: "applications.related.review.open"),
                                   identifier: "applications.related.review.open",
                                   // What the review lets you pick (readable, attributable files of known size).
                                   bytes: result.files.filter(vm.canSelectRelatedCandidate)
                                       .reduce(UInt64(0)) { $0 &+ ($1.logicalSize ?? 0) }) {
                        vm.openRelatedReview(inventoryID: app.inventoryId)
                    }
            )
        }
    }

    private func resultStatus(_ status: FfiApplicationRelatedStatus) -> String {
        switch status {
        case .completed: String(localized: "applications.related.status.completed")
        case .partial: String(localized: "applications.related.status.partial")
        case .cancelled: String(localized: "applications.related.status.cancelled")
        }
    }

    static func classificationLabel(_ classification: FfiApplicationRelatedClassification) -> String {
        switch classification {
        case .attributable: String(localized: "applications.related.class.attributable")
        case .shared: String(localized: "applications.related.class.shared")
        case .userDocument: String(localized: "applications.related.class.userDocument")
        case .ambiguous: String(localized: "applications.related.class.ambiguous")
        }
    }

    fileprivate static func locationLabel(_ location: String) -> String {
        switch location {
        case "Cache": String(localized: "applications.related.location.cache")
        case "Preferences": String(localized: "applications.related.location.preferences")
        case "Application support": String(localized: "applications.related.location.support")
        case "App container": String(localized: "applications.related.location.container")
        case "Shared container": String(localized: "applications.related.location.sharedContainer")
        case "Logs": String(localized: "applications.related.location.logs")
        case "Documents": String(localized: "applications.related.location.documents")
        default: String(localized: "applications.related.location.unknown")
        }
    }

    fileprivate static func reasonLabel(_ reason: String) -> String {
        switch reason {
        case "Exact bundle identifier in an app-specific location": String(localized: "applications.related.reason.exact")
        case "Group container may be used by multiple apps": String(localized: "applications.related.reason.shared")
        case "User-created document; never app-owned by name": String(localized: "applications.related.reason.document")
        case "Bundle identifier is synthetic or shared by multiple installed apps": String(localized: "applications.related.reason.duplicate")
        case "Display-name match is not ownership evidence": String(localized: "applications.related.reason.name")
        default: String(localized: "applications.related.reason.unknown")
        }
    }

    static func accessLabel(_ access: FfiApplicationRelatedAccess) -> String {
        switch access {
        case .readable: String(localized: "applications.related.access.readable")
        case .permissionRequired: String(localized: "applications.related.access.permission")
        case .inaccessible: String(localized: "applications.related.access.inaccessible")
        case .protected: String(localized: "applications.related.access.protected")
        case .skipped: String(localized: "applications.related.access.skipped")
        case .partial: String(localized: "applications.related.access.partial")
        case .failed: String(localized: "applications.related.access.failed")
        }
    }

    private func scanFailureMessage(_ failure: ApplicationsViewModel.RelatedScanFailure) -> String {
        switch failure {
        case .permissionRequired: String(localized: "applications.related.error.permission")
        case .staleBookmark: String(localized: "applications.related.error.stale")
        case .inaccessible: String(localized: "applications.related.error.inaccessible")
        case .failed: String(localized: "applications.related.error.failed")
        }
    }

    private func accessRequestMessage(_ state: AccessState) -> String {
        switch state {
        case .denied: String(localized: "applications.related.error.permission")
        case .staleBookmark: String(localized: "applications.related.error.stale")
        case .notRequested, .granted, .unavailable:
            String(localized: "applications.related.error.inaccessible")
        }
    }
}

/// Selection-only review. Candidate ownership and access come from Rust's
/// structured scan; this screen neither resolves paths nor changes files.
private struct ApplicationRelatedReviewView: View {
    let app: RelatedDataSubject
    @ObservedObject var vm: ApplicationsViewModel

    private let groups: [FfiApplicationRelatedClassification] = [
        .attributable, .shared, .userDocument, .ambiguous
    ]

    var body: some View {
        ScrollView {
            if let result = vm.relatedScan, result.appInventoryId == app.inventoryId {
                VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                        Text(String(localized: "applications.related.review.title"))
                            .font(.system(size: 22, weight: .semibold))
                        Text(String(format: String(localized: "applications.related.review.summary"),
                                    result.files.count, ApplicationRelatedSize.text(result.files),
                                    result.issues.count))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                        if result.status != .completed {
                            Label(
                                result.status == .partial
                                    ? String(localized: "applications.related.status.partial")
                                    : String(localized: "applications.related.status.cancelled"),
                                systemImage: "exclamationmark.triangle"
                            )
                            .foregroundStyle(Theme.warning)
                        }
                        if vm.relatedReviewSnapshot != nil {
                            Label(String(localized: "applications.related.review.prepared"),
                                  systemImage: "checkmark.circle")
                                .foregroundStyle(Theme.applications)
                        }
                    }

                    HStack(spacing: Theme.Spacing.sm) {
                        ApplicationRelatedSearchField(text: $vm.relatedReviewSearchText,
                                                      cancel: { vm.cancelRelatedReview() })
                            .frame(height: 24)
                        Menu {
                            Button(String(localized: "applications.related.review.sortName")) {
                                vm.relatedReviewSortBySize = false
                            }
                            Button(String(localized: "applications.related.review.sortSize")) {
                                vm.relatedReviewSortBySize = true
                            }
                        } label: {
                            Label(vm.relatedReviewSortBySize
                                  ? String(localized: "applications.related.review.sortSize")
                                  : String(localized: "applications.related.review.sortName"),
                                  systemImage: "arrow.up.arrow.down")
                        }
                        .accessibilityLabel(String(localized: "applications.sort"))
                        .accessibilityValue(vm.relatedReviewSortBySize
                            ? String(localized: "applications.related.review.order.sizeDescending")
                            : String(localized: "applications.related.review.order.nameAscending"))
                        .accessibilityIdentifier("applications.related.review.sort")
                    }

                    if vm.isReviewingRelatedData {
                        // Purge's Select All; the summary above already counts what was found.
                        let selectable = vm.visibleRelatedFiles(.attributable).filter(vm.canSelectRelatedCandidate)
                        ResultHeader(
                            tool: "applications.related.review", count: nil,
                            selectAll: SafeFirstSelectAll(entries: selectable.map {
                                .init(key: $0.candidateId, isSafe: true,
                                      isSelected: vm.relatedReviewSelectedIDs.contains($0.candidateId), bytes: $0.logicalSize ?? 0)
                            }, filter: .all),
                            onSelect: { change in
                                change.select.forEach { vm.setRelatedCandidate($0, selected: true) }
                                change.deselect.forEach { vm.setRelatedCandidate($0, selected: false) }
                            }
                        )
                    }

                    if result.files.isEmpty {
                        Text(String(localized: result.status == .completed
                                    ? "applications.related.empty"
                                    : "applications.related.emptyIncomplete"))
                            .foregroundStyle(Theme.textSecondary)
                    }

                    ForEach(groups, id: \.self) { group in
                        if !vm.visibleRelatedFiles(group).isEmpty {
                            groupView(group, result: result)
                        }
                    }
                    if !result.files.isEmpty && groups.allSatisfy({ vm.visibleRelatedFiles($0).isEmpty }) {
                        ContentUnavailableView.search(text: vm.relatedReviewSearchText)
                    }

                    if !result.issues.isEmpty {
                        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                            Text(String(localized: "applications.related.issues"))
                                .font(Theme.Font.cardTitle)
                            ForEach(result.issues.indices, id: \.self) { index in
                                let issue = result.issues[index]
                                Label("\(ApplicationRelatedScanSection.locationLabel(issue.locationLabel)) · \(ApplicationRelatedScanSection.accessLabel(issue.access))",
                                      systemImage: "exclamationmark.triangle")
                                    .font(Theme.Font.caption)
                                    .foregroundStyle(Theme.warning)
                            }
                        }
                    }
                }
                .padding(Theme.Spacing.md)
            }
        }
        .accessibilityIdentifier("applications.related.review")
    }

    private func groupView(
        _ group: FfiApplicationRelatedClassification,
        result: FfiApplicationRelatedScanResult
    ) -> some View {
        let allFiles = result.files.filter { $0.classification == group }
        let visible = vm.visibleRelatedFiles(group)
        return VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack(alignment: .firstTextBaseline) {
                Text(ApplicationRelatedScanSection.classificationLabel(group))
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(group == .attributable ? Theme.applications : Color.secondary)
                Spacer()
                Text(String(format: String(localized: "applications.related.review.groupSummary"),
                            allFiles.count, ApplicationRelatedSize.text(allFiles)))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            Text(groupExplanation(group))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            ForEach(visible, id: \.candidateId) { file in
                itemRow(file)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.related.review.group.\(String(describing: group))")
    }

    private func itemRow(_ file: FfiApplicationRelatedFile) -> some View {
        let canSelect = vm.canSelectRelatedCandidate(file)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .top, spacing: Theme.Spacing.sm) {
                if canSelect {
                    Toggle(isOn: Binding(
                        get: { vm.relatedReviewSelectedIDs.contains(file.candidateId) },
                        set: { vm.setRelatedCandidate(file.candidateId, selected: $0) }
                    )) {
                        Text(file.safeName)
                            .font(Theme.Font.body)
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                    }
                    .toggleStyle(LightCheckboxStyle(showsLabel: true))
                } else {
                    Image(systemName: "lock.fill")
                        .foregroundStyle(Theme.textSecondary)
                        .accessibilityHidden(true)
                    Text(file.safeName)
                        .font(Theme.Font.body)
                        .foregroundStyle(.primary)
                        .lineLimit(2)
                }
                Spacer(minLength: Theme.Spacing.xs)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(file.logicalSize.map { $0.formattedBytes } ?? "—")
                        .font(Theme.Font.caption)
                    if !canSelect {
                        Text(String(localized: file.excluded ? "exclusions.badge" : "applications.related.review.reviewOnly"))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                    }
                }
            }
            Text("\(ApplicationRelatedScanSection.locationLabel(file.locationLabel)) · \(ApplicationRelatedScanSection.accessLabel(file.access))")
            Text(ApplicationRelatedScanSection.reasonLabel(file.attributionReason))
        }
        .font(Theme.Font.caption)
        .foregroundStyle(Theme.textSecondary)
        .padding(Theme.Spacing.sm)
        .background(vm.relatedReviewSelectedIDs.contains(file.candidateId)
                    ? Theme.applications.opacity(0.10) : Theme.surfaceSecondary,
                    in: RoundedRectangle(cornerRadius: Theme.Radius.sm))
        .overlay(RoundedRectangle(cornerRadius: Theme.Radius.sm)
            .strokeBorder(vm.relatedReviewSelectedIDs.contains(file.candidateId)
                          ? Theme.applications.opacity(0.7) : Theme.divider, lineWidth: 1))
        .accessibilityIdentifier("applications.related.review.item.\(file.candidateId)")
    }

    private func groupExplanation(_ group: FfiApplicationRelatedClassification) -> String {
        switch group {
        case .attributable: String(localized: "applications.related.review.explainAttributable")
        case .shared: String(localized: "applications.related.review.explainShared")
        case .userDocument: String(localized: "applications.related.review.explainDocument")
        case .ambiguous: String(localized: "applications.related.review.explainAmbiguous")
        }
    }
}

/// Native search field so the Review's initial key view is explicit too.
struct ApplicationRelatedSearchField: NSViewRepresentable {
    @Binding var text: String
    let cancel: () -> Void

    final class SearchField: NSTextField {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            window?.initialFirstResponder = self
            window?.makeFirstResponder(self)
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var text: Binding<String>
        var cancel: () -> Void
        init(text: Binding<String>, cancel: @escaping () -> Void) {
            self.text = text
            self.cancel = cancel
        }
        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSTextField else { return }
            text.wrappedValue = field.stringValue
        }
        func control(_ control: NSControl, textView: NSTextView, doCommandBy command: Selector) -> Bool {
            guard command == #selector(NSResponder.cancelOperation(_:)) else { return false }
            cancel()
            return true
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(text: $text, cancel: cancel) }
    func makeNSView(context: Context) -> SearchField {
        let field = SearchField()
        field.isBezeled = true
        field.bezelStyle = .roundedBezel
        field.usesSingleLineMode = true
        field.placeholderString = String(localized: "applications.related.review.search")
        field.setAccessibilityLabel(field.placeholderString)
        field.setAccessibilityIdentifier("applications.related.review.search")
        field.delegate = context.coordinator
        return field
    }
    func updateNSView(_ field: SearchField, context: Context) {
        context.coordinator.text = $text
        context.coordinator.cancel = cancel
        Self.synchronizeText(text, in: field)
    }

    static func synchronizeText(_ text: String, in field: NSTextField) {
        // The field editor owns an in-progress edit. A queued SwiftUI render
        // must not replace it with an older binding value and end editing.
        // Opening a new Review remounts the field for an external query reset.
        if field.currentEditor() == nil, field.stringValue != text { field.stringValue = text }
    }
}

// MARK: - Preview

private struct ApplicationRelatedTrashConfirmationView: View {
    let app: RelatedDataSubject
    let confirmation: FfiApplicationRelatedTrashSelection
    let cancel: () -> Void
    let move: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Theme.Spacing.md) {
                app.icon
                    .frame(width: 42, height: 42)
                VStack(alignment: .leading) {
                    Text(String(localized: "applications.related.trash.confirmTitle"))
                        .font(Theme.Font.sectionHeader)
                    Text(app.name).foregroundStyle(Theme.textSecondary)
                }
                Spacer()
            }
            .padding(Theme.Spacing.lg)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    Text(String(format: String(localized: "applications.related.trash.summary"),
                                confirmation.items.count, confirmation.logicalSize.formattedBytes))
                        .font(Theme.Font.body)
                    Text(String(localized: "applications.related.trash.explanation"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    if case .historical = app {
                        Text(String(localized: "applications.historical.explanation"))
                            .font(Theme.Font.caption).foregroundStyle(Theme.warning)
                    }
                    ForEach(confirmation.items, id: \.candidateId) { item in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Text(item.safeName).font(Theme.Font.body).lineLimit(2)
                                Spacer(minLength: Theme.Spacing.sm)
                                Text((item.logicalSize ?? 0).formattedBytes)
                                    .font(Theme.Font.caption)
                            }
                            Text(ApplicationRelatedScanSection.locationLabel(item.locationLabel))
                            Text(ApplicationRelatedScanSection.reasonLabel(item.attributionReason))
                        }
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .padding(Theme.Spacing.md)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
                    }
                }
                .padding(Theme.Spacing.lg)
            }
            Divider()
            HStack {
                Button(String(localized: "applications.related.trash.cancel"), action: cancel)
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button(String(localized: "applications.related.trash.move"), action: move)
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.dangerFill)
            }
            .padding(Theme.Spacing.lg)
        }
        .frame(minWidth: 500, minHeight: 400)
        .accessibilityIdentifier("applications.related.trash.confirmation")
    }
}

private struct ApplicationRelatedTrashResultView: View {
    let result: FfiApplicationRelatedTrashResult

    /// How many items moved, in one line; anything not moved is a grey note, never a warning.
    /// The counts and each item's outcome are under Details.
    var body: some View {
        ResultSummary(
            tone: result.terminal == .completed ? .calm : .neutral,
            conclusion: String(format: String(localized: "applications.related.trash.resultSummary"),
                               Int(result.confirmedMovedCount),
                               result.confirmedMovedLogicalBytes.formattedBytes),
            note: ([result.terminal == .completed ? nil : terminalWarning,
                    String(localized: "applications.related.trash.notFreed")] as [String?])
                .compactMap { $0 }.joined(separator: "\n"),
            nextStep: String(localized: "result.nothingToDo"),
            identifier: "applications.related.trash.result"
        ) {
            ResultDetailLine(text: [FfiApplicationRelatedTrashItemTerminal.failed, .rejected, .skipped, .indeterminate]
                .map { terminal in "\(result.items.filter { $0.terminal == terminal }.count) \(label(terminal))" }
                .joined(separator: " · "))
            ForEach(result.items, id: \.candidateId) { item in
                ResultDetailLine(text: "\(item.safeName) · \(label(item.terminal))",
                                 value: item.logicalSize.formattedBytes)
            }
        }
    }

    private func label(_ terminal: FfiApplicationRelatedTrashItemTerminal) -> String {
        switch terminal {
        case .movedToTrash: String(localized: "applications.related.trash.moved")
        case .failed: String(localized: "applications.related.trash.failed")
        case .rejected: String(localized: "applications.related.trash.rejected")
        case .skipped: String(localized: "applications.related.trash.skipped")
        case .indeterminate: String(localized: "applications.related.trash.unknown")
        }
    }

    private var terminalWarning: String {
        switch result.terminal {
        case .runningAppUnavailable: String(localized: "applications.related.trash.running")
        case .runningApp: String(localized: "applications.related.trash.runningActive")
        case .indeterminate: String(localized: "applications.related.trash.indeterminate")
        case .completed: ""
        case .partial, .cancelled: String(localized: "applications.related.trash.partial")
        }
    }
}

#Preview("App Detail — No Update") {
    AppDetailSheet(
        app: FfiInstalledApp(
            inventoryId: "preview-vscode",
            name: "Visual Studio Code",
            bundleId: "com.microsoft.VSCode",
            path: "/Applications/Visual Studio Code.app",
            version: "1.95.0",
            size: 524_288_000,
            isAppStore: false
        ),
        updateInfo: nil,
        isUninstalling: false,
        isUpdating: false,
        onUpdate: {},
        onUninstall: {}
    )
    .environment(AppState())
}

#Preview("App Detail — Update Available") {
    AppDetailSheet(
        app: FfiInstalledApp(
            inventoryId: "preview-slack",
            name: "Slack",
            bundleId: "com.tinyspeck.slackmacgap",
            path: "/Applications/Slack.app",
            version: "4.40.120",
            size: 312_000_000,
            isAppStore: false
        ),
        updateInfo: FfiUpdatableApp(
            name: "Slack",
            bundleId: "com.tinyspeck.slackmacgap",
            path: "/Applications/Slack.app",
            currentVersion: "4.40.120",
            latestVersion: "4.41.0",
            updateSource: "brew", availability: .updateAvailable,
            executionReady: true
        ),
        isUninstalling: false,
        isUpdating: false,
        onUpdate: {},
        onUninstall: {}
    )
    .environment(AppState())
}

/// The size line of related data. Rows whose size was not measured are not counted as 0.
enum ApplicationRelatedSize {
    static func text(_ files: [FfiApplicationRelatedFile]) -> String {
        let known = files.compactMap(\.logicalSize)
        guard !known.isEmpty else { return String(localized: "applications.related.size.unknown") }
        let total = known.reduce(UInt64(0)) { $0.addingReportingOverflow($1).overflow ? .max : $0 + $1 }.formattedBytes
        return known.count < files.count
            ? String(format: String(localized: "applications.related.size.atLeast"), total) : total
    }
}
