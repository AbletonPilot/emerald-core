import SwiftUI
import EmeraldRustFFI

/// Reusable 3-step flow container: Scan → Review → Clean.
///
/// Provides the standard CleanMyMac-style workflow pattern used by
/// System Junk, Mail Attachments, Trash Bins, Privacy, Downloads,
/// and other cleanup-oriented screens.
///
/// Generic over the scan result type to support different data shapes.
///
/// ```swift
/// ScanCleanFlowView(
///     title: "System Junk",
///     icon: "trash.circle",
///     color: Theme.cleanup,
///     onScan: { try await bridge.scanJunk(fullScan: true) },
///     onClean: { paths in try await bridge.cleanup(filePaths: paths, options: opts) },
///     resultsContent: { result in JunkResultsList(result: result) }
/// )
/// ```
struct ScanCleanFlowView<Result, ResultsContent: View>: View {
    /// Screen title
    let title: String

    /// Starts a scan when it changes while the screen is idle, as if the scan button were pressed.
    let scanRequest: UUID?

    /// SF Symbol icon name
    let icon: String

    /// Accent color for this flow
    let color: Color
    let confirmationMessage: String
    let preflightConfiguration: WorkspacePreflightConfiguration?
    let destructiveActionTitle: String?
    let reviewStatusDescription: ((Result) -> String)?
    let idlePrimaryActionTitle: String?
    /// One line under the title before the first scan.
    let idleSubtitle: String?
    let onIdlePrimaryAction: (() async -> Void)?
    let idleContent: ((@escaping () -> Void) -> AnyView)?
    let confirmationAccessIdentity: String?
    let confirmationItems: ((Result, Set<String>) -> [ScanCleanConfirmation.Item]?)?
    let confirmationContent: ((
        ScanCleanConfirmation,
        @escaping () -> Void,
        @escaping () -> Void
    ) -> AnyView)?
    /// The size of a selection, for the result bar's one line.
    let selectionBytes: ((Result, Set<String>) -> UInt64)?
    /// The primary action's title for a selection, when it depends on how the items go.
    let primaryActionTitle: ((Result, Set<String>) -> String)?

    /// Async scan operation returning a result (fallback when no progress variant is provided)
    let onScan: () async throws -> Result

    /// Async cleanup operation with selected file paths (fallback when no progress variant is provided)
    let onClean: ([String]) async throws -> CleanSummary

    /// Extracts selectable file paths from the scan result
    let extractPaths: (Result) -> [String]

    /// Optional scan with real-time progress from Rust FFI via ``ProgressTracker``.
    /// When provided, overrides ``onScan`` and updates the ProgressRing during scanning.
    let onScanWithProgress: ((CancellationToken) async -> (stream: AsyncStream<FfiProgressInfo>, task: Task<Result, Error>))?

    /// Optional cleanup with real-time progress from Rust FFI via ``ProgressTracker``.
    /// When provided, overrides ``onClean`` and updates the ProgressRing during cleaning.
    let onCleanWithProgress: (([String], CancellationToken) async -> (stream: AsyncStream<FfiProgressInfo>, task: Task<CleanSummary, Error>))?

    /// View builder for the results section
    let resultsContent: (Result, Binding<Set<String>>) -> ResultsContent

    // MARK: - Initializer

    init(
        title: String,
        scanRequest: UUID? = nil,
        icon: String,
        color: Color = Theme.emerald,
        confirmationMessage: String = String(localized: "scanFlow.confirm.message"),
        preflightConfiguration: WorkspacePreflightConfiguration? = nil,
        destructiveActionTitle: String? = nil,
        reviewStatusDescription: ((Result) -> String)? = nil,
        idlePrimaryActionTitle: String? = nil,
        idleSubtitle: String? = nil,
        onIdlePrimaryAction: (() async -> Void)? = nil,
        idleContent: ((@escaping () -> Void) -> AnyView)? = nil,
        confirmationAccessIdentity: String? = nil,
        confirmationItems: ((Result, Set<String>) -> [ScanCleanConfirmation.Item]?)? = nil,
        confirmationContent: ((
            ScanCleanConfirmation,
            @escaping () -> Void,
            @escaping () -> Void
        ) -> AnyView)? = nil,
        selectionBytes: ((Result, Set<String>) -> UInt64)? = nil,
        primaryActionTitle: ((Result, Set<String>) -> String)? = nil,
        onScan: @escaping () async throws -> Result,
        onClean: @escaping ([String]) async throws -> CleanSummary,
        extractPaths: @escaping (Result) -> [String],
        onScanWithProgress: ((CancellationToken) async -> (stream: AsyncStream<FfiProgressInfo>, task: Task<Result, Error>))? = nil,
        onCleanWithProgress: (([String], CancellationToken) async -> (stream: AsyncStream<FfiProgressInfo>, task: Task<CleanSummary, Error>))? = nil,
        @ViewBuilder resultsContent: @escaping (Result, Binding<Set<String>>) -> ResultsContent
    ) {
        self.title = title
        self.scanRequest = scanRequest
        self.icon = icon
        self.color = color
        self.confirmationMessage = confirmationMessage
        self.preflightConfiguration = preflightConfiguration
        self.destructiveActionTitle = destructiveActionTitle
        self.reviewStatusDescription = reviewStatusDescription
        self.idlePrimaryActionTitle = idlePrimaryActionTitle
        self.idleSubtitle = idleSubtitle
        self.onIdlePrimaryAction = onIdlePrimaryAction
        self.idleContent = idleContent
        self.confirmationAccessIdentity = confirmationAccessIdentity
        self.confirmationItems = confirmationItems
        self.confirmationContent = confirmationContent
        self.selectionBytes = selectionBytes
        self.primaryActionTitle = primaryActionTitle
        self.onScan = onScan
        self.onClean = onClean
        self.extractPaths = extractPaths
        self.onScanWithProgress = onScanWithProgress
        self.onCleanWithProgress = onCleanWithProgress
        self.resultsContent = resultsContent
    }

    @State private var state: FlowState = .idle
    /// What the running cleanup was asked to clean, for its count-up.
    @State private var cleaningBytes: UInt64 = 0
    @State private var scanResult: Result?
    @State private var selectedPaths: Set<String> = []
    @State private var cleanSummary: CleanSummary?
    @State private var errorMessage: String?
    @State private var progress: Double?
    @State private var progressMessage: String?
    @State private var showCleanConfirmation = false
    @StateObject private var selectedFileConfirmation = ScanCleanConfirmationState()
    @State private var reviewIdentity: String?
    @State private var reviewAccessIdentity: String?
    @State private var activeScanTask: Task<Void, Never>?
    @State private var activeScanID: UUID?
    @State private var activeCleanTask: Task<Void, Never>?
    @State private var activeCleanID: UUID?
    @State private var isStopping = false
    @State private var activeCancelToken: CancellationToken?

    var body: some View {
        GeometryReader { _ in
            // Bound intrinsic review height so long translations cannot push the footer offscreen.
            // The header stays in one place in every state; only what is under it changes.
            VStack(spacing: 0) {
                ScreenHeader(icon: icon, tint: color, title: title, subtitle: headerSubtitle)
                    .frame(maxWidth: 980)
                    .padding(.horizontal, Theme.Spacing.xxl)
                    .padding(.top, Theme.Spacing.xl)
                    .padding(.bottom, Theme.Spacing.md)
                    .frame(maxWidth: .infinity)
                Group {
                    if case .idle = state {
                        idleView
                    } else if case .reviewing = state, let result = scanResult {
                        reviewWorkspace(result)
                    } else if case .completed = state {
                        completedWorkspace
                    } else {
                        ScrollView { flowContent }
                            .scrollBounceBehavior(.basedOnSize)
                    }
                }
                .frame(maxHeight: .infinity)
            }
        }
        .background(Theme.surfacePrimary)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .destructiveConfirmation(
            String(format: String(localized: String.LocalizationValue(selectedPaths.count == 1 ? "scanFlow.confirm.title.singular" : "scanFlow.confirm.title")), selectedPaths.count),
            message: confirmationMessage,
            confirmTitle: destructiveActionTitle ?? String(localized: "Clean"),
            isPresented: $showCleanConfirmation
        ) {
            scheduleClean(candidateIDs: Array(selectedPaths))
        }
        .sheet(item: selectedFileConfirmationBinding) { confirmation in
            if let confirmationContent {
                confirmationContent(
                    confirmation,
                    { cancelSelectedFileConfirmation(id: confirmation.id) },
                    { confirmSelectedFileConfirmation(id: confirmation.id) }
                )
            }
        }
        .onChange(of: selectedPaths) {
            invalidateSelectedFileConfirmation()
        }
        .task(id: scanRequest) {
            // A tool that already ran (finished, stopped, failed, cleaned) scans again. Only a running
            // scan or clean, or a review the user already selected in, is left as it is.
            guard scanRequest != nil, state != .scanning, state != .cleaning,
                  !(state == .reviewing && !selectedPaths.isEmpty) else { return }
            await performScan()
        }
        .onChange(of: confirmationAccessIdentity) {
            invalidateSelectedFileConfirmation()
            if confirmationItems != nil, state == .reviewing {
                selectedPaths = []
                // Keep the old result informational until a new scan. Even restoring
                // the old grant identity must not revive a revoked review.
                reviewAccessIdentity = nil
            }
        }
        .announcesScan({
            switch state {
            case .idle: return .idle
            case .scanning: return .scanning
            case .scanCancelled: return .stopped
            case .reviewing: return .finished(nil)
            case .cleaning: return .cleaning
            case .completed: return .cleaned
            case .error: return .failed
            }
        }(), tool: title)
        .onDisappear {
            invalidateSelectedFileConfirmation()
        }
    }

    // MARK: - Header

    /// The tool's own description; the result itself is said once, below. Only a review whose
    /// folder access changed puts that here.
    private var headerSubtitle: String {
        if state == .reviewing, reviewAccess != .current { return statusDescription }
        return idleSubtitle ?? statusDescription
    }

    private var statusDescription: String {
        switch state {
        case .idle:
            return String(localized: "scanFlow.status.idle")
        case .scanning:
            return String(localized: "scanFlow.status.scanning")
        case .scanCancelled:
            return String(localized: "scanFlow.scan.cancelled.title")
        case .reviewing:
            switch reviewAccess {
            case .needsFolder:
                return String(localized: "scanFlow.review.accessRemoved")
            case .needsScan:
                return String(localized: "scanFlow.review.rescanAfterAccessChange")
            case .current:
                break
            }
            if let scanResult, let reviewStatusDescription {
                return reviewStatusDescription(scanResult)
            }
            return String(localized: "scanFlow.status.reviewing")
        case .cleaning:
            return String(localized: "scanFlow.status.cleaning")
        case .completed:
            if let summary = cleanSummary {
                return summary.completionReceipt
            }
            return String(localized: "scanFlow.status.done")
        case .error:
            return String(localized: "common.errorOccurred")
        }
    }

    // MARK: - Flow Content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            idleView
        case .scanning:
            scanningView
        case .scanCancelled:
            cancelledScanView
        case .reviewing:
            if let result = scanResult {
                resultsContent(result, $selectedPaths)
            }
        case .cleaning:
            cleaningView
        case .completed:
            completionResult
        case .error:
            errorView
        }
    }

    // MARK: - Idle State

    @ViewBuilder
    private var idleView: some View {
        if let idleContent {
            idleContent { Task { await performIdlePrimaryAction() } }
        } else if let preflightConfiguration {
            WorkspacePreflightView(
                configuration: preflightConfiguration,
                tint: color
            ) {
                CircularScanButton(
                    title: idlePrimaryActionTitle ?? String(localized: "common.scan"),
                    tint: color
                ) {
                    Task { await performIdlePrimaryAction() }
                }
            }
        } else {
            IdleHero(
                icon: icon,
                tint: color,
                title: title,
                subtitle: String(localized: "scanFlow.status.idle")
            ) {
                CircularScanButton(title: String(localized: "common.scan"), tint: color) {
                    Task { await performScan() }
                }
            }
        }
    }

    // MARK: - Scanning State

    private var scanningView: some View {
        StateCard(
            title: String(localized: "scanFlow.status.scanning"),
            detail: progressMessage ?? String(localized: "scanFlow.analyzing"),
            secondary: StateCardAction(title: String(localized: "Cancel"), identifier: "scan.cancel") {
                activeScanID = nil
                activeScanTask?.cancel()
                activeCancelToken?.cancel()
                activeScanTask = nil
                activeCancelToken = nil
                progress = nil
                progressMessage = nil
                scanResult = nil
                selectedPaths = []
                state = .scanCancelled
            }
        ) {
            progressVisual
        }
        .accessibilityIdentifier("state.scanning")
    }

    private var progressVisual: some View {
        ScanHero(color: Theme.emerald, size: 148) {
            ProgressRing(progress: progress, lineWidth: 8, size: 80, color: Theme.accent)
        }
    }

    private var cancelledScanView: some View {
        StateCard(
            title: String(localized: "scanFlow.scan.cancelled.title"),
            detail: String(localized: "scanFlow.scan.cancelled.detail"),
            primary: StateCardAction(
                title: String(localized: "common.scanAgain"),
                icon: "arrow.clockwise",
                identifier: "scan.cancelled.rescan"
            ) { Task { await performScan() } }
        ) {
            HeroEmblem(symbol: "stop.fill", tint: Theme.Tile.performance)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("scan.cancelled")
    }

    // MARK: - Review State

    private var reviewAccess: ScanCleanReviewAccess {
        ScanCleanReviewAccess(
            requiresGrant: confirmationItems != nil && state == .reviewing,
            scannedGrantID: reviewAccessIdentity,
            currentGrantID: confirmationAccessIdentity
        )
    }

    private func reviewWorkspace(_ result: Result) -> some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.Spacing.xl) {
                    resultsContent(result, $selectedPaths)
                        .disabled(reviewAccess != .current)
                }
                .frame(maxWidth: 980, alignment: .topLeading)
                .padding(.horizontal, Theme.Spacing.xxl)
                .padding(.top, Theme.Spacing.sm)
                .padding(.bottom, Theme.Spacing.xl)
                .frame(maxWidth: .infinity, alignment: .top)
            }

            reviewActionBar
        }
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("scan.review.workspace")
    }

    private var reviewActionBar: some View {
        ResultBar(
            tool: "scan",
            status: ResultBar.selection(
                count: selectedPaths.count,
                bytes: scanResult.flatMap { result in selectionBytes?(result, selectedPaths) }
            ),
            statusIsActive: !selectedPaths.isEmpty && reviewAccess == .current,
            sameSettings: { Task { await performScan() } },
            changeSettings: returnToStart,
            // Without the folder there is nothing to clean: asking for it is the one primary action.
            primary: reviewAccess == .needsFolder
                ? ResultAction(title: idlePrimaryActionTitle ?? String(localized: "common.scanAgain"),
                               icon: "folder.badge.plus", identifier: "scan.review.primary") {
                    Task { await performIdlePrimaryAction() }
                }
                : ResultAction(title: primaryTitle, icon: "trash.fill", identifier: "scan.clean",
                               isDisabled: selectedPaths.isEmpty || reviewAccess != .current,
                               bytes: scanResult.flatMap { result in selectionBytes?(result, selectedPaths) }) {
                    // It only opens the frozen confirmation, whose own button is the destructive one.
                    requestCleanConfirmation()
                },
            identifier: "scan.review.actionBar"
        )
    }

    private var primaryTitle: String {
        scanResult.flatMap { primaryActionTitle?($0, selectedPaths) }
            ?? removalActionTitle(for: selectedPaths.count)
    }

    private func removalActionTitle(for count: Int) -> String {
        if let destructiveActionTitle {
            return "\(destructiveActionTitle) (\(count))"
        }
        return String(
            format: String(localized: String.LocalizationValue(
                count == 1 ? "scanFlow.cleanCount.singular" : "scanFlow.cleanCount"
            )),
            count
        )
    }

    // MARK: - Cleaning State

    private var cleaningView: some View {
        CleaningProgressView(
            plannedBytes: cleaningBytes,
            fraction: onCleanWithProgress == nil ? nil : progress,
            status: progressMessage ?? String(localized: "scanFlow.cleaningUp"),
            stop: onCleanWithProgress == nil ? nil : StateCardAction(
                title: String(localized: isStopping ? "scanFlow.cleaning.stopping" : "scanFlow.cleaning.stop"),
                identifier: "scan.cleaning.stop",
                isDisabled: isStopping
            ) { requestCleanupStop() },
            // A Swift Task cancellation cannot interrupt a batch without progress support:
            // keep the receipt observer alive and never offer a fake Cancel.
            footnote: onCleanWithProgress == nil
                ? String(localized: "scanFlow.cleaning.waitForResult")
                : (isStopping ? String(localized: "scanFlow.cleaning.stopping.detail") : nil)
        )
    }

    // MARK: - Completed State

    private var completedWorkspace: some View {
        GeometryReader { viewport in
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: Theme.Spacing.xl) {
                        completionResult
                            .frame(maxWidth: .infinity)
                    }
                    .frame(maxWidth: 980, alignment: .topLeading)
                    .padding(.horizontal, Theme.Spacing.xxl)
                    .padding(.bottom, Theme.Spacing.xl)
                    .frame(maxWidth: .infinity, alignment: .top)
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .accessibilityIdentifier("scan.completed.scroll")

                completedActionBar
            }
            // Bound the result to the split-view viewport. Its ideal content
            // height must not push the persistent rescan action off-window.
            .frame(width: viewport.size.width, height: viewport.size.height, alignment: .top)
            .clipped()
        }
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("scan.completed.workspace")
    }

    private var completionResult: some View {
        CleanupResultView(
            summary: cleanSummary ?? CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: [])
        )
        .accessibilityIdentifier("scan.completed")
    }

    /// Only the next step: the outcome is said once, in the result above.
    private var completedActionBar: some View {
        ResultBar(
            tool: "scan",
            status: cleanSummary?.completionTitle ?? String(localized: "scanFlow.status.done"),
            sameSettings: {
                cleanSummary = nil
                selectedPaths = []
                Task { await performScan() }
            },
            changeSettings: returnToStart,
            identifier: "scan.completed.actionBar"
        )
    }

    // MARK: - Error State

    private var errorView: some View {
        StateCard(
            title: String(localized: "common.errorOccurred"),
            detail: errorMessage ?? String(localized: "common.unexpectedError"),
            primary: StateCardAction(
                title: String(localized: "common.tryAgain"),
                icon: "arrow.clockwise",
                identifier: "scan.error.retry"
            ) {
                errorMessage = nil
                Task { await performScan() }
            }
        ) {
            HeroEmblem(symbol: "exclamationmark.triangle.fill", tint: Theme.Tile.protection)
        }
        .accessibilityLabel(String(format: String(localized: "errorState.a11y"),
                                   errorMessage ?? String(localized: "common.unexpectedError")))
        .accessibilityIdentifier("state.error")
    }

    // MARK: - Actions

    @MainActor
    private func performIdlePrimaryAction() async {
        if let onIdlePrimaryAction {
            await onIdlePrimaryAction()
        } else {
            await performScan()
        }
    }

    @MainActor
    private func performScan() async {
        guard activeCleanID == nil, state != .cleaning else { return }
        // Cancel any in-flight scan before starting a new one to prevent
        // orphaned tasks from corrupting state (audit #5 — CRITICAL fix)
        activeScanTask?.cancel()
        activeCancelToken?.cancel()
        activeScanTask = nil
        activeCancelToken = nil
        invalidateSelectedFileConfirmation()
        reviewIdentity = nil
        reviewAccessIdentity = nil
        let scanID = UUID()
        activeScanID = scanID

        state = .scanning
        progress = nil
        progressMessage = nil
        selectedPaths = []
        let accessIdentityAtScan = confirmationAccessIdentity

        if let onScanWithProgress {
            let cancelToken = CancellationToken()
            activeCancelToken = cancelToken
            progress = 0.0

            let (stream, resultTask) = await onScanWithProgress(cancelToken)
            guard activeScanID == scanID else {
                cancelToken.cancel()
                resultTask.cancel()
                return
            }

            activeScanTask = Task {
                let progressObserver = Task {
                    for await info in stream {
                        guard !Task.isCancelled, activeScanID == scanID else { break }
                        self.progress = info.percentage / 100.0
                        self.progressMessage = info.message
                    }
                }
                defer { progressObserver.cancel() }

                do {
                    let result = try await resultTask.value
                    guard activeScanID == scanID, !Task.isCancelled else { return }
                    scanResult = result
                    selectedPaths = Set(extractPaths(result))
                    reviewIdentity = UUID().uuidString
                    reviewAccessIdentity = accessIdentityAtScan
                    progress = 1.0
                    state = .reviewing
                } catch is CancellationError {
                    guard activeScanID == scanID else { return }
                    if state == .scanning { state = .scanCancelled }
                } catch {
                    guard activeScanID == scanID else { return }
                    if Task.isCancelled {
                        if state == .scanning { state = .scanCancelled }
                    } else {
                        errorMessage = error.emeraldUserMessage
                        state = .error
                    }
                }
                guard activeScanID == scanID else { return }
                activeScanID = nil
                activeCancelToken = nil
                progressMessage = nil
            }
        } else {
            activeScanTask = Task {
                do {
                    try Task.checkCancellation()
                    let result = try await onScan()
                    try Task.checkCancellation()
                    guard activeScanID == scanID else { return }
                    scanResult = result
                    selectedPaths = Set(extractPaths(result))
                    reviewIdentity = UUID().uuidString
                    reviewAccessIdentity = accessIdentityAtScan
                    state = .reviewing
                } catch is CancellationError {
                    guard activeScanID == scanID else { return }
                    if state == .scanning { state = .scanCancelled }
                } catch {
                    guard activeScanID == scanID, !Task.isCancelled else { return }
                    errorMessage = error.emeraldUserMessage
                    state = .error
                }
                if activeScanID == scanID { activeScanID = nil }
            }
        }
    }

    @MainActor
    private func performClean(
        _ candidateIDs: [String],
        execution: ScanCleanConfirmationExecution? = nil
    ) async {
        guard !candidateIDs.isEmpty else { return }
        cleaningBytes = scanResult.flatMap { selectionBytes?($0, Set(candidateIDs)) } ?? 0
        if execution == nil {
            state = .cleaning
            progress = nil
            progressMessage = nil
        }

        if let onCleanWithProgress {
            let cancelToken = CancellationToken()
            let cleanID = UUID()

            let authorizedCandidateIDs: [String]
            if let execution {
                guard let frozenIDs = selectedFileConfirmation.beginIfCurrent(
                    execution,
                    currentContext: currentConfirmationContext(),
                    onAuthorized: { _ in
                        state = .cleaning
                        progress = nil
                        progressMessage = nil
                        activeCancelToken = cancelToken
                        activeCleanID = cleanID
                        isStopping = false
                        progress = 0.0
                    }
                ) else {
                    return
                }
                authorizedCandidateIDs = frozenIDs
            } else {
                activeCancelToken = cancelToken
                activeCleanID = cleanID
                isStopping = false
                progress = 0.0
                authorizedCandidateIDs = candidateIDs
            }
            let (stream, resultTask) = await onCleanWithProgress(authorizedCandidateIDs, cancelToken)
            // Setup may suspend while scope changes or the view disappears.
            // Always drain an accepted operation; only its own execution may publish.
            guard activeCleanID == cleanID else {
                cancelToken.cancel()
                _ = try? await resultTask.value
                return
            }

            activeCleanTask = Task {
                let progressObserver = Task {
                    for await info in stream {
                        guard !Task.isCancelled, activeCleanID == cleanID else { break }
                        self.progress = info.percentage / 100.0
                        self.progressMessage = info.message
                    }
                }
                defer { progressObserver.cancel() }

                do {
                    let summary = try await resultTask.value
                    guard activeCleanID == cleanID else { return }
                    cleanSummary = summary
                    progress = 1.0
                    state = .completed
                } catch is CancellationError {
                    guard activeCleanID == cleanID else { return }
                    cleanupEndedWithoutReceipt()
                } catch {
                    guard activeCleanID == cleanID else { return }
                    cleanupEndedWithoutReceipt()
                }
                guard activeCleanID == cleanID else { return }
                activeCleanID = nil
                activeCleanTask = nil
                activeCancelToken = nil
                isStopping = false
                progressMessage = nil
            }
        } else if let execution {
            guard let frozenIDs = selectedFileConfirmation.beginIfCurrent(
                execution,
                currentContext: currentConfirmationContext(),
                onAuthorized: { _ in
                    state = .cleaning
                    progress = nil
                    progressMessage = nil
                }
            ) else {
                return
            }
            do {
                let summary = try await onClean(frozenIDs)
                cleanSummary = summary
                state = .completed
            } catch is CancellationError {
                cleanupEndedWithoutReceipt()
            } catch {
                errorMessage = error.emeraldUserMessage
                state = .error
            }
        } else {
            activeCleanTask = Task {
                do {
                    let summary = try await onClean(candidateIDs)
                    cleanSummary = summary
                    state = .completed
                } catch is CancellationError {
                    cleanupEndedWithoutReceipt()
                } catch {
                    errorMessage = error.emeraldUserMessage
                    state = .error
                }
            }
        }
    }

    private var selectedFileConfirmationBinding: Binding<ScanCleanConfirmation?> {
        Binding(
            get: { selectedFileConfirmation.pending },
            set: { _ in }
        )
    }

    private func requestCleanConfirmation() {
        guard let confirmationItems, confirmationContent != nil else {
            showCleanConfirmation = true
            return
        }
        guard let scanResult,
              let context = currentConfirmationContext(),
              let items = confirmationItems(scanResult, selectedPaths) else {
            invalidateSelectedFileConfirmation()
            return
        }

        selectedFileConfirmation.prepare(items: items, context: context)
    }

    private func cancelSelectedFileConfirmation(id: UUID) {
        selectedFileConfirmation.cancel(id: id)
    }

    private func confirmSelectedFileConfirmation(id: UUID) {
        guard let context = currentConfirmationContext(),
              let execution = selectedFileConfirmation.consumeExecution(id: id, context: context) else {
            return
        }
        scheduleClean(
            candidateIDs: execution.candidateIDs,
            execution: execution
        )
    }

    private func scheduleClean(
        candidateIDs: [String],
        execution: ScanCleanConfirmationExecution? = nil
    ) {
        guard !candidateIDs.isEmpty else { return }
        if let execution {
            guard selectedFileConfirmation.isCurrent(
                execution,
                currentContext: currentConfirmationContext()
            ) else {
                return
            }
            activeCleanTask = Task { @MainActor in
                await performClean(candidateIDs, execution: execution)
            }
        } else {
            Task { @MainActor in
                await performClean(candidateIDs)
            }
        }
    }

    /// "Change Settings": back to the start screen. Nothing of the last review or receipt stays;
    /// the chosen folder lives outside this flow and is kept.
    private func returnToStart() {
        guard state != .cleaning else { return }
        activeScanID = nil
        activeScanTask?.cancel()
        activeCancelToken?.cancel()
        activeScanTask = nil
        activeCancelToken = nil
        invalidateSelectedFileConfirmation()
        reviewIdentity = nil
        reviewAccessIdentity = nil
        scanResult = nil
        selectedPaths = []
        cleanSummary = nil
        progress = nil
        progressMessage = nil
        state = .idle
    }

    private func invalidateSelectedFileConfirmation() {
        selectedFileConfirmation.invalidate()
        if state == .cleaning {
            requestCleanupStop()
            return
        }
        // Invalidation still prevents a queued submission. Once the engine has
        // started, however, cancelling its observer cannot undo file moves.
        guard confirmationContent != nil, state != .cleaning else { return }
        activeCleanTask?.cancel()
        activeCleanTask = nil
    }

    private func requestCleanupStop() {
        guard state == .cleaning, onCleanWithProgress != nil else { return }
        isStopping = true
        activeCancelToken?.cancel()
    }

    private func cleanupEndedWithoutReceipt() {
        // A one-shot preview may already be consumed and some moves may have
        // finished. Never revive its old selection or invent a zero-file result.
        errorMessage = String(localized: "scanFlow.cleaning.resultUnavailable")
        state = .error
    }

    private func currentConfirmationContext() -> ScanCleanConfirmationContext? {
        guard let reviewIdentity,
              let reviewAccessIdentity,
              let confirmationAccessIdentity,
              reviewAccessIdentity == confirmationAccessIdentity else {
            return nil
        }
        return ScanCleanConfirmationContext(
            reviewIdentity: reviewIdentity,
            accessIdentity: confirmationAccessIdentity,
            selectedIDs: selectedPaths
        )
    }
}

// MARK: - Flow State

extension ScanCleanFlowView {
    enum FlowState: Equatable {
        case idle
        case scanning
        case scanCancelled
        case reviewing
        case cleaning
        case completed
        case error
    }
}

// MARK: - Clean Summary

/// Standardized cleanup result summary across all cleanup flows.
struct CleanSummary {
    struct ControlledOutcome {
        let terminal: FfiSystemJunkCleanupTerminal
        let failedFiles: UInt64?
        let notAttemptedFiles: UInt64?
        let failureReason: FfiSystemJunkCleanupFailureReason?

        init(
            terminal: FfiSystemJunkCleanupTerminal,
            failedFiles: UInt64?,
            notAttemptedFiles: UInt64?,
            failureReason: FfiSystemJunkCleanupFailureReason? = nil
        ) {
            self.terminal = terminal
            self.failedFiles = failedFiles
            self.notAttemptedFiles = notAttemptedFiles
            self.failureReason = failureReason
        }
    }

    let controlledOutcome: ControlledOutcome?
    let filesDeleted: UInt64
    let plannedFiles: UInt64
    let isDryRun: Bool
    let bytesFreed: UInt64
    let logicalBytesRemoved: UInt64
    let availableCapacityDelta: UInt64
    let availableCapacityMeasured: Bool
    let bytesReadyToReclaim: UInt64
    let mode: FfiDeletionMode
    let durationSecs: Double
    let errors: [String]

    init(
        filesDeleted: UInt64,
        bytesFreed: UInt64,
        durationSecs: Double,
        errors: [String],
        plannedFiles: UInt64? = nil,
        isDryRun: Bool = false,
        logicalBytesRemoved: UInt64? = nil,
        availableCapacityDelta: UInt64 = 0,
        availableCapacityMeasured: Bool = false,
        bytesReadyToReclaim: UInt64 = 0,
        mode: FfiDeletionMode = .permanentDelete,
        controlledOutcome: ControlledOutcome? = nil
    ) {
        self.controlledOutcome = controlledOutcome
        self.filesDeleted = filesDeleted
        self.plannedFiles = plannedFiles ?? filesDeleted
        self.isDryRun = isDryRun
        self.bytesFreed = bytesFreed
        self.logicalBytesRemoved = logicalBytesRemoved ?? bytesFreed
        self.availableCapacityDelta = availableCapacityDelta
        self.availableCapacityMeasured = availableCapacityMeasured
        self.bytesReadyToReclaim = bytesReadyToReclaim
        self.mode = mode
        self.durationSecs = durationSecs
        self.errors = errors
    }

    init(_ result: FfiCleanupResult, controlledOutcome: ControlledOutcome? = nil) {
        self.init(
            filesDeleted: result.filesDeleted,
            bytesFreed: result.bytesFreed,
            durationSecs: result.durationSecs,
            errors: result.errors,
            plannedFiles: result.plannedFiles,
            isDryRun: result.isDryRun,
            logicalBytesRemoved: result.logicalBytesRemoved,
            availableCapacityDelta: result.availableCapacityDelta,
            availableCapacityMeasured: result.availableCapacityMeasured,
            bytesReadyToReclaim: result.bytesReadyToReclaim,
            mode: result.mode,
            controlledOutcome: controlledOutcome
        )
    }

    init(_ result: FfiSystemJunkCleanupResult) {
        self.init(result.summary, controlledOutcome: ControlledOutcome(
            terminal: result.terminal,
            failedFiles: result.failedFiles,
            notAttemptedFiles: result.notAttemptedFiles,
            failureReason: result.failureReason
        ))
    }

    /// Removed at once. A selected-folder receipt counts Trash moves as removed from the folder
    /// too, so the part still waiting in the Trash is taken off.
    var bytesDeletedAtOnce: UInt64 {
        logicalBytesRemoved > bytesReadyToReclaim ? logicalBytesRemoved - bytesReadyToReclaim : 0
    }
    /// One cleanup that both deleted items at once and moved "Check first" items to the Trash.
    var isMixed: Bool { !isDryRun && bytesDeletedAtOnce > 0 && bytesReadyToReclaim > 0 }

    var isCancelled: Bool { controlledOutcome?.terminal == .cancelled }
    var needsRecovery: Bool { controlledOutcome?.terminal == .recoveryRequired }
    private var hasUnconfirmedTrashOutcome: Bool {
        guard !isDryRun, mode == .trash, isPartial, let controlledOutcome else { return false }
        return controlledOutcome.failedFiles == nil || controlledOutcome.notAttemptedFiles == nil
    }
    var followUpGuidance: String? {
        if needsRecovery || hasUnconfirmedTrashOutcome { return String(localized: "cleanupResult.recovery.detail") }
        if !isDryRun,
           mode == .trash,
           controlledOutcome?.terminal == .partial,
           controlledOutcome?.failureReason == .insufficientSpace,
           (controlledOutcome?.failedFiles ?? 0) > 0 {
            return String(localized: "cleanupResult.remaining.insufficientSpace")
        }
        guard !isDryRun, mode == .trash, isPartial else { return nil }
        return String(localized: String.LocalizationValue(filesDeleted == 0
            ? "cleanupResult.remaining.noneMoved"
            : "cleanupResult.remaining.someMoved"))
    }
    var completionTitle: String {
        if needsRecovery { return String(localized: "cleanupResult.title.recovery") }
        if isCancelled { return String(localized: "cleanupResult.title.cancelled") }
        // Not "partially completed" when nothing was removed at all.
        if isPartial, !isDryRun, filesDeleted == 0, logicalBytesRemoved == 0 {
            return String(localized: "cleanupResult.title.none")
        }
        if isPartial { return String(localized: "cleanupResult.title.partial") }
        return String(localized: "cleanupResult.title.default")
    }

    var isPartial: Bool {
        if let controlledOutcome, controlledOutcome.terminal != .completed { return true }
        return !isDryRun && (!errors.isEmpty || filesDeleted < plannedFiles)
    }

    var isSuccess: Bool { !isPartial && errors.isEmpty }
    var displayedFileCount: UInt64 { isDryRun ? plannedFiles : filesDeleted }
    var filesMetricLabel: String {
        if isDryRun { return String(localized: "cleanupResult.stat.wouldRemove") }
        if hasUnconfirmedTrashOutcome { return String(localized: "cleanupResult.stat.confirmedTrashMoves") }
        if isMixed { return String(localized: "cleanupResult.stat.itemsCleaned") }
        if mode == .trash { return String(localized: "cleanupResult.stat.itemsMovedToTrash") }
        return String(localized: "cleanupResult.stat.filesRemoved")
    }

    var trashSizeMetricLabel: String {
        hasUnconfirmedTrashOutcome
            ? String(localized: "cleanupResult.stat.confirmedTrashSize")
            : String(localized: "cleanupResult.stat.readyToReclaim")
    }

    var completionStatusDescription: String {
        if needsRecovery || hasUnconfirmedTrashOutcome { return String(localized: "cleanupResult.recovery.detail") }
        if mode == .trash || isMixed {
            return [completionReceipt, followUpGuidance].compactMap { $0 }.joined(separator: " ")
        }
        return completionReceipt
    }

    /// The receipt alone, one sentence; the follow-up guidance is shown on its own line.
    var completionReceipt: String {
        if needsRecovery || hasUnconfirmedTrashOutcome { return String(localized: "cleanupResult.recovery.detail") }
        if isMixed {
            return String(
                format: String(localized: "scanFlow.status.completed.mixed"),
                bytesDeletedAtOnce.formattedBytes,
                bytesReadyToReclaim.formattedBytes,
                Int(filesDeleted)
            )
        }
        if mode == .trash {
            let key: String.LocalizationValue = filesDeleted == 1
                ? "scanFlow.status.completed.trash.singular"
                : "scanFlow.status.completed.trash"
            return String(
                format: String(localized: key),
                bytesReadyToReclaim.formattedBytes,
                Int(filesDeleted)
            )
        }

        let key: String.LocalizationValue = filesDeleted == 1
            ? "scanFlow.status.completed.singular"
            : "scanFlow.status.completed"
        return String(
            format: String(localized: key),
            bytesFreed.formattedBytes,
            Int(filesDeleted)
        )
    }
}

// MARK: - Previews

#Preview("Idle") {
    ScanCleanFlowView(
        title: "System Junk",
        icon: "trash.circle",
        color: Theme.cleanup,
        onScan: { "mock result" },
        onClean: { _ in CleanSummary(filesDeleted: 42, bytesFreed: 1_073_741_824, durationSecs: 1.2, errors: []) },
        extractPaths: { _ in ["/tmp/mock"] },
        resultsContent: { result, _ in
            Text("Found: \(result)")
        }
    )
    .frame(width: 800, height: 600)
}
