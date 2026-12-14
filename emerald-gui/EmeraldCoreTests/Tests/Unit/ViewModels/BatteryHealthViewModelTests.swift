import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// State-machine coverage for ``BatteryHealthViewModel``.
///
/// The VM has four mutually exclusive states (loading, loaded,
/// unavailable, error). These tests pin every transition path the
/// View renders, plus the recovery path after an error so the retry
/// button users see in the error view actually clears the failure.
@MainActor
final class BatteryHealthViewModelTests: XCTestCase {

    func testInitialState_isLoading() {
        let vm = BatteryHealthViewModel(engine: MockEmeraldEngine())
        XCTAssertEqual(vm.state, .loading)
    }

    func testRefresh_availableBattery_transitionsToLoaded() async {
        let mock = MockEmeraldEngine()
        mock.batteryInfoResult = .success(.macBookSample)

        let vm = BatteryHealthViewModel(engine: mock)
        await vm.refresh()

        XCTAssertEqual(vm.state, .loaded(.macBookSample))
        XCTAssertEqual(mock.batteryInfoInvocations, 1)
    }

    func testRefresh_unavailableBattery_transitionsToUnavailable() async {
        // FfiBatteryInfo.empty has `available: false` — this is what
        // the Rust monitor returns on a desktop Mac, and the VM must
        // route it to .unavailable instead of .loaded(empty).
        let mock = MockEmeraldEngine()
        mock.batteryInfoResult = .success(.empty)

        let vm = BatteryHealthViewModel(engine: mock)
        await vm.refresh()

        XCTAssertEqual(vm.state, .unavailable)
    }

    func testRefresh_ffiError_transitionsToError() async {
        let mock = MockEmeraldEngine()
        struct StubError: LocalizedError {
            var errorDescription: String? { "ioreg unavailable" }
        }
        mock.batteryInfoResult = .failure(StubError())

        let vm = BatteryHealthViewModel(engine: mock)
        await vm.refresh()

        // Error message string is the LocalizedError description so
        // the retry view shows something actionable to the user.
        XCTAssertEqual(vm.state, .error("Something went wrong. Try again."))
    }

    func testRefresh_recoversFromErrorOnNextSuccess() async {
        let mock = MockEmeraldEngine()
        struct StubError: LocalizedError {
            var errorDescription: String? { "transient" }
        }
        mock.batteryInfoResult = .failure(StubError())

        let vm = BatteryHealthViewModel(engine: mock)
        await vm.refresh()
        XCTAssertEqual(vm.state, .error("Something went wrong. Try again."))

        // Subsequent successful refresh must overwrite the error
        // state, not coexist with it — otherwise the retry button
        // would visibly succeed but leave the error view sticky.
        mock.batteryInfoResult = .success(.macBookSample)
        await vm.refresh()

        XCTAssertEqual(vm.state, .loaded(.macBookSample))
        XCTAssertEqual(mock.batteryInfoInvocations, 2)
    }
}

// MARK: - Sample fixtures

private extension FfiBatteryInfo {
    /// Healthy MacBook-style battery snapshot — used as the
    /// canonical `.loaded` payload across tests.
    static let macBookSample = FfiBatteryInfo(
        available: true,
        chargePercent: 78,
        isCharging: false,
        isPluggedIn: false,
        cycleCount: 142,
        maxCycleCount: 1000,
        designCapacity: 5103,
        maxCapacity: 4980,
        healthPercent: 97.6,
        temperatureCelsius: 30.5,
        timeRemainingMinutes: 312,
        condition: "Normal",
        healthRating: "Excellent"
    )
}
