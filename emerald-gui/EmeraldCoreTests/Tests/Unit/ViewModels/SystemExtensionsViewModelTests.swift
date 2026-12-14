import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``SystemExtensionsViewModel``.
///
/// Covers: scan grouping/ordering + failure routing, the Endpoint-Security
/// deactivation guard, confirmation gating, deactivation happy path (re-scan) /
/// refusal surfacing / re-entrancy guard / argument passing, and cancel.
@MainActor
final class SystemExtensionsViewModelTests: XCTestCase {

    // MARK: - Scan

    func testStartScan_groupsByCategoryInSecurityOrder() async {
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .success(
            FfiSystemExtensionsResult(extensions: [
                ext("com.driver.a", name: "Driver A", category: "Driver Extension"),
                ext("com.eps.b", name: "EDR B", category: "Endpoint Security", securityCritical: true),
                ext("com.net.c", name: "VPN C", category: "Network Extension")
            ])
        )
        let vm = SystemExtensionsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(mock.scanSystemExtensionsInvocations, 1)
        XCTAssertEqual(
            vm.groupedExtensions.map(\.category),
            ["Endpoint Security", "Network Extension", "Driver Extension"],
            "Groups must be ordered most-security-relevant first, empty categories dropped"
        )
        XCTAssertEqual(vm.deactivatableCount, 2, "Only the non-Endpoint-Security extensions are deactivatable")
    }

    func testStartScan_empty_landsLoaded() async {
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .success(.empty)
        let vm = SystemExtensionsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.isEmpty)
        XCTAssertTrue(vm.groupedExtensions.isEmpty)
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-list-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .failure(ScanFailure())
        let vm = SystemExtensionsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .error("stub-list-failed"))
        XCTAssertTrue(vm.extensions.isEmpty)
    }

    // MARK: - Deactivation guard

    func testCanDeactivate_falseForSecurityCritical() async {
        let vm = await loadedVM([
            ext("com.eps.b", name: "EDR B", category: "Endpoint Security", securityCritical: true),
            ext("com.net.c", name: "VPN C", category: "Network Extension")
        ])

        XCTAssertFalse(vm.canDeactivate(vm.extensions[0]))
        XCTAssertTrue(vm.canDeactivate(vm.extensions[1]))
    }

    func testRequestDeactivate_securityCritical_isNoOp() async {
        let vm = await loadedVM([ext("com.eps.b", name: "EDR B", category: "Endpoint Security", securityCritical: true)])

        vm.requestDeactivate(vm.extensions[0])

        XCTAssertNil(vm.pendingDeactivation, "An Endpoint Security extension must never enter the deactivation flow")
        XCTAssertFalse(vm.showDeactivateConfirmation)
    }

    func testRequestDeactivate_nonCritical_opensConfirmation() async {
        let vm = await loadedVM([ext("com.net.c", name: "VPN C", category: "Network Extension")])

        vm.requestDeactivate(vm.extensions[0])

        XCTAssertEqual(vm.pendingDeactivation?.bundleId, "com.net.c")
        XCTAssertTrue(vm.showDeactivateConfirmation)
    }

    // MARK: - Deactivation execution

    func testConfirmDeactivate_success_passesArgsAndRescans() async {
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .success(
            FfiSystemExtensionsResult(extensions: [ext("com.net.c", name: "VPN C", category: "Network Extension")])
        )
        mock.deactivateSystemExtensionResult = .success(FfiDeactivateResult(deactivated: 1, errors: []))
        let vm = SystemExtensionsViewModel(engine: mock)
        await vm.startScan() // scan #1
        vm.requestDeactivate(vm.extensions[0])

        await vm.confirmDeactivate()

        XCTAssertEqual(mock.deactivateSystemExtensionInvocations, 1)
        XCTAssertEqual(mock.deactivateSystemExtensionLastBundleId, "com.net.c")
        XCTAssertEqual(mock.deactivateSystemExtensionLastDryRun, false, "A real deactivation must not be a dry run")
        XCTAssertEqual(mock.scanSystemExtensionsInvocations, 2, "A successful deactivation must re-scan to refresh state")
        XCTAssertNil(vm.pendingDeactivation)
        XCTAssertNil(vm.deactivatingBundleId)
        XCTAssertNil(vm.deactivateError)
    }

    func testConfirmDeactivate_refusal_surfacesErrorAndDoesNotRescan() async {
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .success(
            FfiSystemExtensionsResult(extensions: [ext("com.net.c", name: "VPN C", category: "Network Extension")])
        )
        mock.deactivateSystemExtensionResult = .success(
            FfiDeactivateResult(deactivated: 0, errors: ["com.net.c: target no longer present — refused"])
        )
        let vm = SystemExtensionsViewModel(engine: mock)
        await vm.startScan() // scan #1
        vm.requestDeactivate(vm.extensions[0])

        await vm.confirmDeactivate()

        XCTAssertEqual(vm.deactivateError, "com.net.c: target no longer present — refused", "Refusals must be surfaced, never swallowed")
        XCTAssertEqual(mock.scanSystemExtensionsInvocations, 1, "A refused deactivation must not trigger a re-scan")
        XCTAssertNil(vm.deactivatingBundleId)
    }

    func testConfirmDeactivate_throws_landsErrorMessage() async {
        struct DeactivateFailure: LocalizedError {
            var errorDescription: String? { "stub-admin-cancelled" }
        }
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .success(
            FfiSystemExtensionsResult(extensions: [ext("com.net.c", name: "VPN C", category: "Network Extension")])
        )
        mock.deactivateSystemExtensionResult = .failure(DeactivateFailure())
        let vm = SystemExtensionsViewModel(engine: mock)
        await vm.startScan()
        vm.requestDeactivate(vm.extensions[0])

        await vm.confirmDeactivate()

        XCTAssertEqual(vm.deactivateError, "stub-admin-cancelled")
        XCTAssertNil(vm.deactivatingBundleId)
    }

    func testConfirmDeactivate_reentrancyGuard_dropsSecondConcurrentCall() async {
        let mock = MockEmeraldEngine()
        mock.deactivateSystemExtensionResult = .success(.empty)
        let vm = SystemExtensionsViewModel(engine: mock)
        vm.pendingDeactivation = ext("com.net.c", name: "VPN C", category: "Network Extension")
        vm.deactivatingBundleId = "com.net.c" // simulate an in-flight deactivation

        await vm.confirmDeactivate()

        XCTAssertEqual(mock.deactivateSystemExtensionInvocations, 0, "Re-entrant deactivation must short-circuit")
    }

    func testConfirmDeactivate_noPending_isNoOp() async {
        let mock = MockEmeraldEngine()
        let vm = SystemExtensionsViewModel(engine: mock)

        await vm.confirmDeactivate()

        XCTAssertEqual(mock.deactivateSystemExtensionInvocations, 0)
    }

    func testCancelDeactivate_clearsPending() async {
        let vm = await loadedVM([ext("com.net.c", name: "VPN C", category: "Network Extension")])
        vm.requestDeactivate(vm.extensions[0])

        vm.cancelDeactivate()

        XCTAssertNil(vm.pendingDeactivation)
        XCTAssertFalse(vm.showDeactivateConfirmation)
    }

    // MARK: - Fixtures

    private func ext(
        _ bundleId: String,
        name: String,
        category: String,
        securityCritical: Bool = false
    ) -> FfiSystemExtension {
        FfiSystemExtension(
            teamId: "ABCDE12345",
            bundleId: bundleId,
            name: name,
            version: "1.0",
            category: category,
            state: "activated enabled",
            enabled: true,
            active: true,
            securityCritical: securityCritical
        )
    }

    private func loadedVM(_ extensions: [FfiSystemExtension]) async -> SystemExtensionsViewModel {
        let mock = MockEmeraldEngine()
        mock.scanSystemExtensionsResult = .success(FfiSystemExtensionsResult(extensions: extensions))
        let vm = SystemExtensionsViewModel(engine: mock)
        await vm.startScan()
        return vm
    }
}
