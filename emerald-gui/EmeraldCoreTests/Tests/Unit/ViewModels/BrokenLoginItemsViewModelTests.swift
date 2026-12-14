import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``BrokenLoginItemsViewModel``.
///
/// This is a detection-only screen (no removal), so coverage focuses on the
/// scan lifecycle: success populates items + total scanned and lands loaded,
/// failure surfaces the error, and the derived accessors reflect the result.
@MainActor
final class BrokenLoginItemsViewModelTests: XCTestCase {

    private func makeItem(
        _ name: String,
        missing: String,
        type: String = "legacy agent",
        developer: String? = nil,
        enabled: Bool = true
    ) -> FfiBrokenLoginItem {
        FfiBrokenLoginItem(
            name: name,
            developer: developer,
            itemType: type,
            identifier: "id.\(name)",
            missingPath: missing,
            source: nil,
            enabled: enabled
        )
    }

    private func makeResult(_ items: [FfiBrokenLoginItem], totalScanned: UInt32) -> FfiBrokenLoginItemsResult {
        FfiBrokenLoginItemsResult(items: items, totalScanned: totalScanned)
    }

    // MARK: - startScan

    func testStartScan_success_landsInLoadedWithItemsAndTotal() async {
        let mock = MockEmeraldEngine()
        let items = [
            makeItem("Ghost Helper", missing: "/Applications/Gone.app"),
            makeItem("Stale Agent", missing: "/usr/local/bin/stale", developer: "Acme"),
        ]
        mock.scanBrokenLoginItemsResult = .success(makeResult(items, totalScanned: 42))
        let vm = BrokenLoginItemsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.items.count, 2)
        XCTAssertEqual(vm.totalScanned, 42)
        XCTAssertEqual(mock.scanBrokenLoginItemsInvocations, 1)
    }

    func testStartScan_emptyResult_landsLoadedWithNoItems() async {
        let mock = MockEmeraldEngine()
        mock.scanBrokenLoginItemsResult = .success(makeResult([], totalScanned: 55))
        let vm = BrokenLoginItemsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.items.isEmpty)
        XCTAssertEqual(vm.totalScanned, 55, "total scanned reported even when nothing is broken")
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-btm-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanBrokenLoginItemsResult = .failure(ScanFailure())
        let vm = BrokenLoginItemsViewModel(engine: mock)

        await vm.startScan()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "Something went wrong. Try again.")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
        XCTAssertTrue(vm.items.isEmpty, "no items surfaced on failure")
    }

    // MARK: - Derived accessors

    func testItemsAndTotalScanned_defaultToEmptyBeforeScan() {
        let vm = BrokenLoginItemsViewModel(engine: MockEmeraldEngine())
        XCTAssertTrue(vm.items.isEmpty)
        XCTAssertEqual(vm.totalScanned, 0)
    }
}
