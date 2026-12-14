import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``PrivacyViewModel``.
///
/// The interesting paths here are the two-stage clean flow:
/// `requestClean` opens the first dialog, `preflightAndClean` queries
/// the engine for running browsers and either routes to the second
/// "Quit and Clean?" dialog or drops straight into `performClean`.
/// Each tested branch pre-loads the mock with a deterministic
/// running-browser map.
@MainActor
final class PrivacyViewModelTests: XCTestCase {

    // MARK: - Selection

    func testToggleSelection_addsThenRemovesName() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())

        vm.toggleSelection(browserName: "Chrome")
        XCTAssertEqual(vm.selectedBrowsers, ["Chrome"])

        vm.toggleSelection(browserName: "Chrome")
        XCTAssertTrue(vm.selectedBrowsers.isEmpty)
    }

    func testToggleSelectAll_addsMissingThenClearsAll() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())
        let names: Set<String> = ["Chrome", "Firefox"]

        vm.toggleSelectAll(names)
        XCTAssertEqual(vm.selectedBrowsers, names)

        vm.toggleSelectAll(names)
        XCTAssertTrue(vm.selectedBrowsers.isEmpty)
    }

    // MARK: - requestClean

    func testRequestClean_singleBrowser_recordsAndOpensDialog() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())
        let browser = makeBrowser(name: "Chrome")

        vm.requestClean(browser)

        XCTAssertEqual(vm.cleanSingleBrowser?.browserName, "Chrome")
        XCTAssertTrue(vm.showCleanConfirmation)
    }

    func testRequestClean_batch_clearsAnyPriorSingle() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())
        vm.cleanSingleBrowser = makeBrowser(name: "Stale")

        vm.requestClean(nil)

        XCTAssertNil(vm.cleanSingleBrowser, "Switching from single to batch must clear the prior single-browser scoping")
        XCTAssertTrue(vm.showCleanConfirmation)
    }

    func testCancelCleanConfirmation_clearsSingleBrowser() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())
        vm.cleanSingleBrowser = makeBrowser(name: "Edge")

        vm.cancelCleanConfirmation()

        XCTAssertNil(vm.cleanSingleBrowser)
    }

    // MARK: - performScan

    func testPerformScan_success_landsInResultsSortedAndAllSelected() async {
        let mock = MockEmeraldEngine()
        // Engine returns out-of-order — VM must sort by totalSize desc.
        mock.scanBrowsersResult = .success([
            makeBrowser(name: "Firefox", size: 100),
            makeBrowser(name: "Chrome", size: 500),
            makeBrowser(name: "Safari", size: 300)
        ])
        let vm = PrivacyViewModel(engine: mock)

        await vm.performScan()

        XCTAssertEqual(vm.flowState, .results)
        XCTAssertEqual(vm.browserData.map(\.browserName), ["Chrome", "Safari", "Firefox"], "Browsers must be sorted by totalSize desc so the heaviest privacy footprint shows first")
        XCTAssertEqual(vm.selectedBrowsers, ["Chrome", "Safari", "Firefox"], "Default-select every detected browser so the user can act in one click")
        XCTAssertEqual(mock.scanBrowsersInvocations, 1)
    }

    func testPerformScan_engineFailure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-launchd-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.scanBrowsersResult = .failure(ScanFailure())
        let vm = PrivacyViewModel(engine: mock)

        await vm.performScan()

        XCTAssertEqual(vm.flowState, .error)
        XCTAssertEqual(vm.errorMessage, "Something went wrong. Try again.")
    }

    // MARK: - Pre-flight routing

    func testPreflightAndClean_noRunningBrowsers_dropsStraightIntoClean() async {
        let mock = MockEmeraldEngine()
        mock.cleanBrowserResult = .success(.empty)
        // Default running map is empty — every browser reports "stopped"
        let vm = PrivacyViewModel(engine: mock)
        vm.browserData = [makeBrowser(name: "Safari"), makeBrowser(name: "Chrome")]
        vm.selectedBrowsers = ["Safari", "Chrome"]

        await vm.preflightAndClean()

        XCTAssertEqual(mock.isBrowserRunningInvocations, 2, "Pre-flight must check every browser in the batch")
        XCTAssertFalse(vm.showQuitAndCleanConfirmation, "No running browsers means we skip the second dialog")
        XCTAssertEqual(mock.cleanBrowserInvocations, 2, "Both browsers must clean immediately when none are running")
        XCTAssertEqual(vm.flowState, .completed)
    }

    func testPreflightAndClean_runningBrowsers_opensSecondDialogInsteadOfCleaning() async {
        let mock = MockEmeraldEngine()
        mock.isBrowserRunningMap = [.chrome: true]
        let vm = PrivacyViewModel(engine: mock)
        vm.browserData = [makeBrowser(name: "Safari"), makeBrowser(name: "Chrome")]
        vm.selectedBrowsers = ["Safari", "Chrome"]

        await vm.preflightAndClean()

        XCTAssertTrue(vm.showQuitAndCleanConfirmation, "Running browsers must surface the second dialog before any FFI clean call")
        XCTAssertEqual(vm.runningBrowsersToConfirm.map(\.browserName), ["Chrome"])
        XCTAssertEqual(mock.cleanBrowserInvocations, 0, "No clean call must fire while the second dialog is still open")
        XCTAssertEqual(vm.pendingCleanBatch.map(\.browserName), ["Safari", "Chrome"], "The full batch must be preserved for the post-dialog clean")
    }

    func testPreflightAndClean_emptySelection_isNoOp() async {
        let mock = MockEmeraldEngine()
        let vm = PrivacyViewModel(engine: mock)
        // Neither single nor selected — guard at top of preflight short-circuits
        vm.browserData = [makeBrowser(name: "Safari")]

        await vm.preflightAndClean()

        XCTAssertEqual(mock.isBrowserRunningInvocations, 0)
        XCTAssertEqual(mock.cleanBrowserInvocations, 0)
    }

    func testPreflightAndClean_singleBrowser_clearsScoping() async {
        let mock = MockEmeraldEngine()
        mock.cleanBrowserResult = .success(.empty)
        let vm = PrivacyViewModel(engine: mock)
        vm.cleanSingleBrowser = makeBrowser(name: "Firefox")

        await vm.preflightAndClean()

        XCTAssertNil(vm.cleanSingleBrowser, "Single-browser scoping must clear after the dialog hand-off")
        XCTAssertEqual(mock.cleanBrowserInvocations, 1)
    }

    // MARK: - performClean

    func testPerformClean_quitRunningTrue_propagatesQuitOptionForRunningOnly() async {
        let mock = MockEmeraldEngine()
        mock.cleanBrowserResult = .success(.empty)
        let vm = PrivacyViewModel(engine: mock)
        vm.pendingCleanBatch = [makeBrowser(name: "Safari"), makeBrowser(name: "Chrome")]
        vm.runningBrowsersToConfirm = [makeBrowser(name: "Chrome")]

        await vm.performClean(quitRunning: true)

        XCTAssertEqual(mock.cleanBrowserInvocations, 2)
        XCTAssertEqual(vm.flowState, .completed)
        XCTAssertTrue(vm.pendingCleanBatch.isEmpty, "Pending batch must be cleared so a second clean doesn't double-fire")
        XCTAssertTrue(vm.runningBrowsersToConfirm.isEmpty)
    }

    func testPerformClean_quitRunningFalse_skipsRunningBrowsers() async {
        let mock = MockEmeraldEngine()
        mock.cleanBrowserResult = .success(.empty)
        let vm = PrivacyViewModel(engine: mock)
        vm.pendingCleanBatch = [makeBrowser(name: "Safari"), makeBrowser(name: "Chrome")]
        vm.runningBrowsersToConfirm = [makeBrowser(name: "Chrome")]

        await vm.performClean(quitRunning: false)

        XCTAssertEqual(mock.cleanBrowserInvocations, 1, "Skip-running must clean only the stopped browsers")
        XCTAssertEqual(mock.cleanBrowserLastBrowser, .safari)
    }

    func testPerformClean_skipRunningWithEverythingRunning_returnsToResults() async {
        let mock = MockEmeraldEngine()
        let vm = PrivacyViewModel(engine: mock)
        // Every browser in the batch is also running — Skip Running has nothing left to do
        let chrome = makeBrowser(name: "Chrome")
        vm.pendingCleanBatch = [chrome]
        vm.runningBrowsersToConfirm = [chrome]

        await vm.performClean(quitRunning: false)

        XCTAssertEqual(mock.cleanBrowserInvocations, 0)
        XCTAssertEqual(vm.flowState, .results, "Empty post-skip batch must drop back to results, not completed/cleaning")
    }

    func testPerformClean_engineThrow_recordsFailureRow() async {
        struct CleanFailure: LocalizedError {
            var errorDescription: String? { "stub-locked-db" }
        }
        let mock = MockEmeraldEngine()
        mock.cleanBrowserResult = .failure(CleanFailure())
        let vm = PrivacyViewModel(engine: mock)
        vm.pendingCleanBatch = [makeBrowser(name: "Safari")]

        await vm.performClean(quitRunning: false)

        XCTAssertEqual(vm.cleanResults.count, 1)
        XCTAssertEqual(vm.cleanResults.first?.isSuccess, false)
        XCTAssertEqual(vm.cleanResults.first?.statusReason, "Something went wrong. Try again.")
        XCTAssertEqual(vm.flowState, .completed, "A failed clean must still land in completed so the breakdown card shows the failure")
    }

    // MARK: - Reset paths

    func testRestartFlow_clearsResultsAndReturnsToIdle() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())
        vm.browserData = [makeBrowser(name: "Safari")]
        vm.selectedBrowsers = ["Safari"]
        vm.cleanResults = [.empty]
        vm.flowState = .completed

        vm.restartFlow()

        XCTAssertTrue(vm.browserData.isEmpty)
        XCTAssertTrue(vm.selectedBrowsers.isEmpty)
        XCTAssertTrue(vm.cleanResults.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testDismissError_clearsErrorAndReturnsToIdle() {
        let vm = PrivacyViewModel(engine: MockEmeraldEngine())
        vm.errorMessage = "boom"
        vm.flowState = .error

        vm.dismissError()

        XCTAssertNil(vm.errorMessage)
        XCTAssertEqual(vm.flowState, .idle)
    }

    // MARK: - Fixture helpers

    private func makeBrowser(name: String, size: UInt64 = 1024) -> FfiBrowserData {
        FfiBrowserData(
            browserName: name,
            totalSize: size,
            isInstalled: true,
            dataPaths: ["/stub/\(name)"],
            humanReadableSize: "\(size) B"
        )
    }
}
