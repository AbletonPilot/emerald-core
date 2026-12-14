import SwiftUI
import AppKit
import os
import EmeraldRustFFI

/// Read-only selected-folder review; no selection, confirmation, or mutation caller.
struct BrokenPreferencesView: View {
    @StateObject private var viewModel: BrokenPreferencesViewModel
    @State private var selectedGrantID: String?
    @State private var scanFocusRevision = 0
    @FocusState private var isScanFocused: Bool
    @AccessibilityFocusState(for: .voiceOver) private var isScanAccessibilityFocused: Bool
    @Environment(AppState.self) private var appState
    @Environment(\.scenePhase) private var scenePhase

    init(viewModel: BrokenPreferencesViewModel = BrokenPreferencesViewModel.makeDefault()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    /// The home grant's Preferences folder first (no new permission), then every saved folder.
    private var folders: [FolderAccessGrant] { appState.folderChoices(for: .brokenPreferences, selected: selectedGrantID) }
    private var folder: FolderAccessGrant? {
        if let selectedGrantID { return folders.first { $0.id == selectedGrantID } }
        return folders.first
    }

    var body: some View {
        // Do not let the split view adopt the review's intrinsic content height.
        GeometryReader { _ in workspace }
    }

    private var workspace: some View {
        // Lifecycle invalidation belongs to the workspace, not its changing branch.
        ZStack {
            if viewModel.flowState == .idle {
                WorkspacePreflightView(configuration: preflight, tint: Theme.cleanup, tile: Theme.Tile.cleanup) {
                    folderControls
                } primaryAction: { scanButton }
            } else {
                VStack(spacing: 0) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                            header
                            stateSummary
                            if viewModel.flowState == .permissionRequired {
                                folderControls
                            }
                            if let review = viewModel.review {
                                // The scope sentence is in the header's ⓘ.
                                StatusChip(icon: "folder", text: review.rootLabel)
                                ResultHeader(tool: "brokenPrefs", count: review.items.count)
                                LazyVStack(spacing: Theme.Spacing.sm) {
                                    ForEach(review.items, id: \.candidateId) { item in row(item) }
                                }
                            }
                        }
                        .padding(Theme.Spacing.xl)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if viewModel.flowState == .scanning {
                        Divider()
                        HStack(spacing: Theme.Spacing.md) {
                            Spacer(minLength: 0)
                            Button(String(localized: "Cancel")) { viewModel.cancelScan() }
                                .keyboardShortcut(.cancelAction)
                        }
                        .padding(Theme.Spacing.lg)
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("preferences.review.footer")
                    } else {
                        // Read-only: the same scan again, or back to the setup screen with the
                        // folder kept; nothing here removes anything.
                        ResultBar(
                            tool: "preferences",
                            status: viewModel.review.map {
                                String(format: String(localized: "brokenprefs.review.summary"), $0.items.count,
                                       viewModel.suspectedCount, viewModel.validCount, $0.issues.count)
                            } ?? String(localized: "brokenprefs.review.readOnly"),
                            sameSettings: {
                                Task {
                                    if let folder {
                                        selectedGrantID = folder.id
                                        await viewModel.startScan(grantID: folder.id)
                                    } else {
                                        await chooseFolder(scan: true)
                                    }
                                }
                            },
                            changeSettings: { resetReview("cancel") },
                            identifier: "preferences.review.footer"
                        )
                    }
                }
            }
        }
        .background(Theme.surfacePrimary)
        .accessibilityIdentifier("preferences.workspace")
        #if DEBUG
        .overlay(alignment: .topLeading) {
            if let mode = viewModel.accessibilityFixtureMode {
                Color.clear.frame(width: 1, height: 1).accessibilityElement()
                    .accessibilityIdentifier("preferences.fixture.readOnlyState")
                    .accessibilityLabel(mode)
            }
        }
        #endif
        .onChange(of: appState.folderAccessGrants) { old, new in
            guard let id = viewModel.reviewGrantID,
                  old.grant(for: id) != new.grant(for: id) else { return }
            viewModel.permissionFailed()
        }
        .onChange(of: appState.folderAccessReplacementRevision) { _, _ in
            if viewModel.reviewGrantID != nil { viewModel.contextChanged() }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { Task { await viewModel.validateReview() } }
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didLaunchApplicationNotification)) { _ in
            if viewModel.reviewGrantID != nil { viewModel.contextChanged() }
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didTerminateApplicationNotification)) { _ in
            if viewModel.reviewGrantID != nil { viewModel.contextChanged() }
        }
        .announcesScan({
            switch viewModel.flowState {
            case .idle, .permissionRequired, .stale: return .idle
            case .scanning: return .scanning
            case .review: return .finished(nil)
            case .cancelled: return .stopped
            case .failed: return .failed
            }
        }(), tool: String(localized: "brokenprefs.title"))
        .onDisappear { resetReview("workspaceDisappeared") }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            ScreenHeader(icon: "doc.text.magnifyingglass", tint: Theme.Tile.cleanup,
                         title: String(localized: "brokenprefs.title"),
                         subtitle: String(localized: "brokenprefs.review.readOnly"),
                         info: String(localized: "brokenprefs.review.scope"))
            if viewModel.review == nil, let folder {
                StatusChip(icon: "folder", text: folder.displayName)
            }
        }
    }

    @ViewBuilder private var stateSummary: some View {
        if viewModel.flowState == .scanning {
            HStack { ProgressView(); Text(String(localized: "brokenprefs.status.scanning")) }
                .accessibilityElement(children: .combine)
        } else if let review = viewModel.review {
            resultSummary {
                ResultDetailLine(text: String(format: String(localized: "brokenprefs.review.summary"),
                                              review.items.count, viewModel.suspectedCount,
                                              viewModel.validCount, review.issues.count))
                ForEach(review.issues.indices, id: \.self) { index in
                    ResultDetailLine(text: preferenceIssueReason(review.issues[index]))
                }
                if review.items.isEmpty {
                    ResultDetailLine(text: String(localized: review.terminal == .completed
                                                  ? "brokenprefs.review.empty" : "brokenprefs.review.incompleteEmpty"))
                        .accessibilityIdentifier("preferences.review.empty")
                }
            }
        } else {
            // Access, a stop or a failure before any review: nothing to fold away.
            resultSummary { EmptyView() }
        }
    }

    private func resultSummary<Details: View>(@ViewBuilder details: @escaping () -> Details) -> some View {
        ResultSummary(
            tone: resultTone,
            conclusion: resultConclusion,
            note: viewModel.review.map { $0.terminal == .completed ? nil : String(localized: "result.note.someUnchecked") } ?? nil,
            nextStep: resultTone == .calm ? String(localized: "result.nothingToDo") : nil,
            identifier: "preferences.review.status",
            details: details
        )
    }

    /// Only a completed review with nothing suspect is calm; suspect files are something to look
    /// at, not a risk (a parse error proves nothing about removal). Access, a stop or a failure
    /// changed nothing, so they stay neutral too.
    private var resultTone: ResultTone {
        guard viewModel.flowState == .review, let review = viewModel.review else { return .neutral }
        return review.terminal == .completed && viewModel.suspectedCount == 0 ? .calm : .neutral
    }

    private var resultConclusion: String {
        guard viewModel.flowState == .review else { return stateTitle }
        if viewModel.suspectedCount > 0 {
            return String(format: String(localized: "brokenprefs.result.suspected"), viewModel.suspectedCount)
        }
        return String(localized: "brokenprefs.result.clean")
    }

    private var stateTitle: String {
        switch viewModel.flowState {
        case .idle: return String(localized: "brokenprefs.review.ready")
        case .scanning: return String(localized: "brokenprefs.status.scanning")
        case .review:
            return String(localized: viewModel.review?.terminal == .completed
                          ? "applications.related.status.completed" : "applications.related.status.partial")
        case .cancelled: return String(localized: "applications.related.status.cancelled")
        case .permissionRequired: return String(localized: "brokenprefs.review.permission")
        case .stale: return String(localized: "brokenprefs.review.stale")
        case .failed: return String(localized: "brokenprefs.review.failed")
        }
    }

    private func row(_ item: FfiPreferenceObservation) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            HStack(alignment: .top) {
                Text(item.safeName).font(Theme.Font.cardTitle).lineLimit(2)
                Spacer(minLength: Theme.Spacing.sm)
                Text(item.logicalSize.map(\.formattedBytes) ?? "—").monospacedDigit()
            }
            Text(item.locationLabel).foregroundStyle(Theme.textSecondary)
            Label(validationReason(item.validation), systemImage:
                    item.validation == .validXml || item.validation == .validBinary ? "checkmark.circle" : "exclamationmark.triangle")
                .foregroundStyle(item.validation == .malformed ? Theme.warning : Theme.textSecondary)
            Text(String(localized: "brokenprefs.review.unknownOwner")).foregroundStyle(Theme.textSecondary)
        }
        .font(Theme.Font.caption)
        .padding(Theme.Spacing.md)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.md))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("preferences.review.item.\(item.candidateId)")
    }

    private var folderControls: some View {
        HStack {
            if !folders.isEmpty {
                Menu {
                    ForEach(folders) { grant in
                        Button(appState.folderAccessLabel(for: grant)) {
                            let changed = grant.id != selectedGrantID
                            selectedGrantID = grant.id
                            resetReview("savedFolderSelected")
                            // Another folder is scanned at once.
                            if changed { Task { await viewModel.startScan(grantID: grant.id) } }
                        }
                    }
                } label: { Label(folder?.displayName ?? String(localized: "applications.related.savedFolders"), systemImage: "folder") }
            } else { Text(String(localized: "brokenprefs.review.permission")) }
            Button(String(localized: "folderAccess.add")) { Task { await chooseFolder(scan: true) } }
        }
        .disabled(appState.isFolderPickerPresented)
    }

    private var scanButton: some View {
        // Same shape as every primary action (CircularScanButton), kept inline for its focus bindings.
        Button {
            Task {
                if let folder {
                    selectedGrantID = folder.id
                    await viewModel.startScan(grantID: folder.id)
                }
                else { await chooseFolder(scan: true) }
            }
        } label: {
            Label(String(localized: folder == nil ? "folderAccess.choose" : "common.scan"),
                  systemImage: folder == nil ? "folder.badge.plus" : "magnifyingglass")
                .font(.system(size: 15, weight: .semibold))
                .frame(minWidth: 200, minHeight: 32)
        }
        .buttonStyle(.borderedProminent).controlSize(.large).tint(Theme.accent)
        .keyboardShortcut(.defaultAction)
        .disabled(appState.isFolderPickerPresented || viewModel.flowState == .scanning)
        .accessibilityIdentifier("preferences.scan")
        .focused($isScanFocused)
        .accessibilityFocused($isScanAccessibilityFocused)
        .task(id: scanFocusRevision) {
            guard scanFocusRevision > 0 else { return }
            await Task.yield()
            guard !Task.isCancelled, viewModel.flowState == .idle,
                  appState.selectedSection == .brokenPreferences else { return }
            isScanFocused = true
            isScanAccessibilityFocused = true
        }
    }

    private func resetReview(_ source: String) {
#if DEBUG
        Logger(subsystem: "com.emerald.core", category: "preferences.lifecycle")
            .debug("Preferences reset: \(source, privacy: .public)")
#endif
        viewModel.restartFlow()
        if source == "cancel" { scanFocusRevision &+= 1 }
    }

    private func chooseFolder(scan: Bool) async {
        switch await appState.requestFolderAccess() {
        case .granted(let grant):
            selectedGrantID = grant.id
            if scan { await viewModel.startScan(grantID: grant.id) }
        case .cancelled: break
        case .failed: viewModel.permissionFailed()
        }
    }

    private var preflight: WorkspacePreflightConfiguration {
        .init(accessibilityPrefix: "preferences", icon: "doc.text.magnifyingglass",
              title: String(localized: "brokenprefs.title"), subtitle: String(localized: "brokenprefs.review.scope"),
              scopeTitle: String(localized: "brokenprefs.review.scopeTitle"), scopeItems: [
                .init(id: "plist", icon: "doc.text", title: String(localized: "brokenprefs.review.formats"),
                      detail: String(localized: "brokenprefs.review.limits"))],
              safetyTitle: String(localized: "brokenprefs.review.readOnly"), safetyItems: [
                .init(id: "unknown", icon: "lock", title: String(localized: "brokenprefs.review.unknownOwner"),
                      detail: String(localized: "brokenprefs.review.noEligibility"))],
              workflowTitle: String(localized: "brokenprefs.review.workflow"), workflowSteps: [],
              statusTitle: String(localized: "brokenprefs.review.ready"), statusDetail: String(localized: "brokenprefs.review.readOnly"))
    }
}

func validationReason(_ validation: FfiPreferenceValidation) -> String {
    switch validation {
    case .validXml: return String(localized: "brokenprefs.review.validXml")
    case .validBinary: return String(localized: "brokenprefs.review.validBinary")
    case .malformed: return String(localized: "brokenprefs.review.malformed")
    case .permissionDenied: return String(localized: "brokenprefs.review.denied")
    case .unreadable: return String(localized: "brokenprefs.review.unreadable")
    case .noFollowExcluded: return String(localized: "brokenprefs.review.noFollow")
    case .notRegularFile: return String(localized: "brokenprefs.review.notRegular")
    case .sizeLimit: return String(localized: "brokenprefs.review.sizeLimit")
    case .structureLimit: return String(localized: "brokenprefs.review.structureLimit")
    case .unsupportedFormat: return String(localized: "brokenprefs.review.unsupported")
    case .identityChanged: return String(localized: "brokenprefs.review.changed")
    }
}

private func preferenceIssueReason(_ issue: FfiScanIssueReason) -> String {
    switch issue {
    case .entryBudgetExceeded: return String(localized: "brokenprefs.review.entryLimit")
    case .findingLimitExceeded: return String(localized: "brokenprefs.review.findingLimit")
    case .totalBytesExceeded: return String(localized: "brokenprefs.review.byteLimit")
    case .deadlineExceeded: return String(localized: "brokenprefs.review.deadline")
    case .fileTooLarge: return validationReason(.sizeLimit)
    case .permissionDenied: return validationReason(.permissionDenied)
    case .identityChanged: return validationReason(.identityChanged)
    default: return validationReason(.unreadable)
    }
}
