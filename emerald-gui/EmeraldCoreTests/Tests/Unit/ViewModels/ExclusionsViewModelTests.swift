import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Settings › Exclusions, ported from Purge's excluded-folders sheet (MIT, 7ef6695).
/// Everything here runs against the mock engine: no real list is touched.
@MainActor
final class ExclusionsViewModelTests: XCTestCase {
    private func entry(_ id: String, _ name: String, path: String, created: UInt64,
                       kind: FfiExclusionKind = .path) -> FfiExclusion {
        FfiExclusion(exclusionId: id, displayName: name, path: path, createdUnixMs: created, kind: kind)
    }

    private func model(_ mock: MockEmeraldEngine, grants: [FolderAccessGrant] = []) -> ExclusionsViewModel {
        ExclusionsViewModel(engine: mock, storage: mock, grants: { grants })
    }

    func testLoadShowsEveryEntryWithItsPathAndDate() async {
        let mock = MockEmeraldEngine()
        mock.allExclusionsResult = .success([
            entry("b", "Archive", path: "/Users/me/Movies/Archive", created: 2_000),
            entry("a", "Secret.mov", path: "", created: 1_000, kind: .spaceLens),
        ])
        let vm = model(mock)

        await vm.load()

        XCTAssertEqual(vm.entries.map(\.exclusionId), ["b", "a"])
        XCTAssertNil(vm.message)
    }

    func testAnUnreadableListIsSaidOutLoudNotShownEmpty() async {
        let mock = MockEmeraldEngine()
        mock.allExclusionsResult = .failure(EmeraldError.InternalError(msg: "unavailable"))
        let vm = model(mock)

        await vm.load()

        XCTAssertEqual(vm.message, String(localized: "exclusions.message.unreadable"))
        XCTAssertTrue(vm.loadFailed)
    }

    func testAddingSaysWhatHappenedAndAnnouncesTheChange() async {
        let mock = MockEmeraldEngine()
        let archive = entry("x", "Archive", path: "/Users/me/Archive", created: 1)
        mock.addExclusionResults = [
            "/Users/me/Archive": .success(FfiExclusionAdd(exclusion: archive, outcome: .added)),
            "/Users/me/Archive/a.mov": .success(FfiExclusionAdd(exclusion: archive, outcome: .coveredByFolder)),
        ]
        let vm = model(mock)
        let changed = expectation(forNotification: .emeraldExclusionsDidChange, object: nil)

        await vm.add([URL(fileURLWithPath: "/Users/me/Archive"), URL(fileURLWithPath: "/Users/me/Archive/a.mov")])

        await fulfillment(of: [changed], timeout: 1)
        XCTAssertEqual(mock.addExclusionPaths, ["/Users/me/Archive", "/Users/me/Archive/a.mov"])
        XCTAssertEqual(vm.message, String(format: String(localized: "exclusions.message.added"), 1))
    }

    func testAFailedSaveIsNeverReportedAsExcluded() async {
        let mock = MockEmeraldEngine()
        mock.addExclusionResults = ["/Users/me/Keep": .failure(EmeraldError.InternalError(msg: "disk full"))]
        let vm = model(mock)

        await vm.add([URL(fileURLWithPath: "/Users/me/Keep")])

        XCTAssertEqual(vm.message, String(localized: "exclusions.message.saveFailed"))
    }

    func testRemovingOnlyDropsTheRuleAndAFailureSaysSo() async {
        let mock = MockEmeraldEngine()
        let archive = entry("x", "Archive", path: "/Users/me/Archive", created: 1)
        mock.allExclusionsResult = .success([archive])
        let vm = model(mock)
        await vm.load()

        mock.storageRevokeResult = false
        await vm.remove(archive)
        XCTAssertEqual(vm.message, String(localized: "exclusions.message.removeFailed"))

        mock.storageRevokeResult = true
        mock.allExclusionsResult = .success([])
        await vm.remove(archive)
        XCTAssertEqual(mock.storageRevokeLastExclusionID, "x")
        XCTAssertTrue(vm.entries.isEmpty)
    }

    func testPresenceIsCheckedInsideEachSavedFolderAndOthersAreOutside() async {
        let mock = MockEmeraldEngine()
        mock.allExclusionsResult = .success([
            entry("in", "Archive", path: "/Users/me/Movies/Archive", created: 2),
            entry("gone", "old.mov", path: "/Users/me/Movies/old.mov", created: 1),
            entry("out", "Elsewhere", path: "/Volumes/Disk/Elsewhere", created: 0),
        ])
        mock.exclusionStatesByGrant = ["movies": [
            FfiExclusionState(exclusionId: "in", presence: .found),
            FfiExclusionState(exclusionId: "gone", presence: .missing),
        ]]
        let grant = FolderAccessGrant(id: "movies", displayName: "Movies", state: .granted)
        let vm = model(mock, grants: [grant])

        await vm.load()

        XCTAssertEqual(vm.presence["in"], .found)
        XCTAssertEqual(vm.presence["gone"], .missing)
        XCTAssertEqual(vm.presence["out"], .outsideSavedFolders)
    }
}
