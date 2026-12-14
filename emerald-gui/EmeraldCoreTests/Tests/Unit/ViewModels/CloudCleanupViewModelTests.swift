import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction + iCloud-only safety coverage for ``CloudCleanupViewModel``.
@MainActor
final class CloudCleanupViewModelTests: XCTestCase {

    // MARK: - startScan

    func testStartScan_success_landsInLoaded() async {
        let mock = MockEmeraldEngine()
        let providers = [
            makeProvider(name: "iCloud Drive", rootPath: "/Users/me/Library/Mobile Documents", largeFiles: [
                makeFile(path: "/iCloud/big.dmg", size: 5_000_000_000, evictable: true)
            ]),
            makeProvider(name: "Dropbox", rootPath: "/Users/me/Dropbox", largeFiles: [
                makeFile(path: "/Dropbox/movie.mov", size: 2_000_000_000, evictable: false)
            ])
        ]
        mock.scanCloudResult = .success(makeResult(providers: providers, totalCloudSize: 7_000_000_000))
        let vm = CloudCleanupViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.providers.count, 2)
        XCTAssertEqual(mock.scanCloudInvocations, 1)
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-cloud-not-available" }
        }
        let mock = MockEmeraldEngine()
        mock.scanCloudResult = .failure(ScanFailure())
        let vm = CloudCleanupViewModel(engine: mock)

        await vm.startScan()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "Something went wrong. Try again.")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - iCloudProvider / iCloudEvictableFiles

    func testICloudProvider_picksOnlyTheICloudOne_evenWhenItsNotFirst() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "Dropbox", rootPath: "/Dropbox"),
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud"),
            makeProvider(name: "Google Drive", rootPath: "/GoogleDrive")
        ], totalCloudSize: 0)

        XCTAssertEqual(vm.iCloudProvider?.provider, "iCloud Drive",
                       "iCloud detection must be by exact provider name — order in the array is engine-defined and could shift")
    }

    func testICloudEvictableFiles_dedupesByPath_andKeepsOnlyEvictable() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        let dupPath = "/iCloud/large-and-old.zip"
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud", largeFiles: [
                makeFile(path: dupPath, size: 1_000, evictable: true),
                makeFile(path: "/iCloud/large-only.bin", size: 2_000, evictable: true),
                makeFile(path: "/iCloud/locked.bin", size: 3_000, evictable: false)
            ], oldFiles: [
                // Same file appears in oldFiles too — must dedupe
                // by path so the View never renders it twice.
                makeFile(path: dupPath, size: 1_000, evictable: true),
                makeFile(path: "/iCloud/old-only.bin", size: 4_000, evictable: true)
            ])
        ], totalCloudSize: 0)

        let paths = Set(vm.iCloudEvictableFiles.map(\.path))

        XCTAssertEqual(paths, [
            "/iCloud/large-and-old.zip",
            "/iCloud/large-only.bin",
            "/iCloud/old-only.bin"
        ], "Eviction list must dedupe by path AND skip non-evictable files — non-evictable files showing up here would let the user select something the engine will silently reject")
    }

    // MARK: - selectedEvictableSize

    func testSelectedEvictableSize_excludesNonICloudPaths() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud", largeFiles: [
                makeFile(path: "/iCloud/a", size: 1_000, evictable: true)
            ]),
            makeProvider(name: "Dropbox", rootPath: "/Dropbox", largeFiles: [
                makeFile(path: "/Dropbox/b", size: 9_999, evictable: false)
            ])
        ], totalCloudSize: 11_000)
        // Even if selection state somehow includes a Dropbox path,
        // the byte total must NOT count it — eviction is iCloud-only
        // and the UI promise of "free X bytes" must hold.
        vm.selectedFiles = ["/iCloud/a", "/Dropbox/b"]

        XCTAssertEqual(vm.selectedEvictableSize, 1_000,
                       "Non-iCloud paths must NOT contribute to selectedEvictableSize — the user is promised this many bytes will be freed locally, and Dropbox eviction isn't supported")
    }

    func testSelectedEvictableSize_excludesNonEvictableICloudFiles() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud", largeFiles: [
                makeFile(path: "/iCloud/evictable", size: 100, evictable: true),
                makeFile(path: "/iCloud/locked", size: 999, evictable: false)
            ])
        ], totalCloudSize: 1_099)
        vm.selectedFiles = ["/iCloud/evictable", "/iCloud/locked"]

        XCTAssertEqual(vm.selectedEvictableSize, 100,
                       "Non-evictable iCloud files must NOT contribute — engine returns isEvictable=false for files brctl can't touch (already remote-only, sync conflict, etc.) and the freed-bytes preview must not lie about them")
    }

    // MARK: - Provider expansion

    func testToggleProviderExpansion_isMutuallyExclusive() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())

        vm.toggleProviderExpansion("iCloud Drive")
        XCTAssertEqual(vm.expandedProvider, "iCloud Drive")

        // Opening another provider implicitly collapses the first
        // — only one panel can be open at a time.
        vm.toggleProviderExpansion("Dropbox")
        XCTAssertEqual(vm.expandedProvider, "Dropbox",
                       "Tapping a different provider must replace the expanded one — having two panels open simultaneously would let the user select files from both and break the iCloud-only invariant in the action bar")

        // Tapping the currently-expanded provider closes it.
        vm.toggleProviderExpansion("Dropbox")
        XCTAssertNil(vm.expandedProvider)
    }

    // MARK: - toggleSelectAllForTab

    func testToggleSelectAllForTab_iCloud_largeTab_selectsOnlyEvictable() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        let provider = makeProvider(name: "iCloud Drive", rootPath: "/iCloud",
            largeFiles: [
                makeFile(path: "/iCloud/big1.dmg", size: 1_000, evictable: true),
                makeFile(path: "/iCloud/big2.dmg", size: 2_000, evictable: true),
                makeFile(path: "/iCloud/locked.dmg", size: 3_000, evictable: false)
            ],
            oldFiles: [makeFile(path: "/iCloud/old.txt", size: 100, evictable: true)]
        )
        vm.scanResult = makeResult(providers: [provider], totalCloudSize: 6_100)
        vm.activeTab = .large

        vm.toggleSelectAllForTab(provider: provider)

        XCTAssertEqual(vm.selectedFiles, ["/iCloud/big1.dmg", "/iCloud/big2.dmg"],
                       "Select-All for the Large tab must only pick evictable Large files — locked files would be silently rejected by the engine and the old-tab file isn't even visible")
    }

    func testToggleSelectAllForTab_iCloud_secondTap_deselects() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        let provider = makeProvider(name: "iCloud Drive", rootPath: "/iCloud",
            largeFiles: [
                makeFile(path: "/iCloud/a", size: 1, evictable: true),
                makeFile(path: "/iCloud/b", size: 1, evictable: true)
            ]
        )
        vm.scanResult = makeResult(providers: [provider], totalCloudSize: 2)
        vm.activeTab = .large
        vm.toggleSelectAllForTab(provider: provider)
        XCTAssertEqual(vm.selectedFiles.count, 2)

        vm.toggleSelectAllForTab(provider: provider)

        XCTAssertTrue(vm.selectedFiles.isEmpty,
                      "Second tap of select-all must deselect — same smart-toggle pattern as the row checkbox")
    }

    func testToggleSelectAllForTab_nonICloudProvider_isNoOp() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        let dropbox = makeProvider(name: "Dropbox", rootPath: "/Dropbox",
            largeFiles: [makeFile(path: "/Dropbox/a.zip", size: 1, evictable: true)]
        )
        vm.scanResult = makeResult(providers: [dropbox], totalCloudSize: 1)

        vm.toggleSelectAllForTab(provider: dropbox)

        XCTAssertTrue(vm.selectedFiles.isEmpty,
                      "Select-All on Dropbox must be a no-op — non-iCloud files can't be evicted, so adding them to selection would mislead the action-bar count")
    }

    // MARK: - executeEviction
    //
    // The load-bearing safety boundary. The View *should* prevent
    // non-iCloud / non-evictable files from reaching `selectedFiles`,
    // but executeEviction is the last gate before a destructive
    // engine call. Two tests pin the filtering.

    func testExecuteEviction_filtersOutNonICloudPaths_beforeEngineCall() async {
        let mock = MockEmeraldEngine()
        mock.evictIcloudFilesResult = FfiCloudEvictResult(
            filesEvicted: 1, bytesFreed: 100, errors: [], durationMs: 10
        )
        let vm = CloudCleanupViewModel(engine: mock)
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud", largeFiles: [
                makeFile(path: "/iCloud/legit.dmg", size: 100, evictable: true)
            ]),
            makeProvider(name: "Dropbox", rootPath: "/Dropbox", largeFiles: [
                makeFile(path: "/Dropbox/wrong.zip", size: 999, evictable: false)
            ])
        ], totalCloudSize: 1_099)
        // Selection includes a Dropbox path — even with defense-in-
        // depth in the View, the VM gate must drop it before the
        // engine call so a sufficiently weird code path can't trash
        // a non-iCloud file via `brctl evict` (which would just
        // throw, but the user's confirmation dialog promised iCloud-
        // only behavior so we honor that contract).
        vm.selectedFiles = ["/iCloud/legit.dmg", "/Dropbox/wrong.zip"]

        await vm.executeEviction()

        XCTAssertEqual(mock.evictIcloudFilesLastPaths, ["/iCloud/legit.dmg"],
                       "executeEviction MUST filter non-iCloud paths out before the engine call — even if they slip into selectedFiles, sending them to evictIcloudFiles violates the user-facing 'iCloud only' contract")
        XCTAssertEqual(mock.evictIcloudFilesInvocations, 1)
    }

    func testExecuteEviction_filtersOutNonEvictableICloudFiles() async {
        let mock = MockEmeraldEngine()
        mock.evictIcloudFilesResult = FfiCloudEvictResult(
            filesEvicted: 1, bytesFreed: 100, errors: [], durationMs: 10
        )
        let vm = CloudCleanupViewModel(engine: mock)
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud", largeFiles: [
                makeFile(path: "/iCloud/evictable.dmg", size: 100, evictable: true),
                makeFile(path: "/iCloud/locked.dmg", size: 999, evictable: false)
            ])
        ], totalCloudSize: 1_099)
        vm.selectedFiles = ["/iCloud/evictable.dmg", "/iCloud/locked.dmg"]

        await vm.executeEviction()

        XCTAssertEqual(mock.evictIcloudFilesLastPaths, ["/iCloud/evictable.dmg"],
                       "Non-evictable iCloud files must be filtered out before the engine call — sending them in produces partial-success errors that look like our bug rather than 'engine couldn't touch it'")
    }

    func testExecuteEviction_emptyEvictableSelection_doesNotCallEngine() async {
        let mock = MockEmeraldEngine()
        let vm = CloudCleanupViewModel(engine: mock)
        // Selection contains only non-evictable / non-iCloud paths
        // → after filtering, paths list is empty → don't call engine.
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "Dropbox", rootPath: "/Dropbox", largeFiles: [
                makeFile(path: "/Dropbox/x", size: 1, evictable: false)
            ])
        ], totalCloudSize: 1)
        vm.selectedFiles = ["/Dropbox/x"]

        await vm.executeEviction()

        XCTAssertEqual(mock.evictIcloudFilesInvocations, 0,
                       "Empty filtered selection must skip the engine call — calling evict with [] would still flip flowState to .completed with 0 files freed and confuse the user")
    }

    func testExecuteEviction_success_landsInCompletedWithEnginePayload() async {
        let mock = MockEmeraldEngine()
        mock.evictIcloudFilesResult = FfiCloudEvictResult(
            filesEvicted: 3, bytesFreed: 5_000_000_000, errors: ["one path failed"], durationMs: 250
        )
        let vm = CloudCleanupViewModel(engine: mock)
        vm.scanResult = makeResult(providers: [
            makeProvider(name: "iCloud Drive", rootPath: "/iCloud", largeFiles: [
                makeFile(path: "/iCloud/a", size: 1_000_000_000, evictable: true),
                makeFile(path: "/iCloud/b", size: 2_000_000_000, evictable: true),
                makeFile(path: "/iCloud/c", size: 2_000_000_000, evictable: true)
            ])
        ], totalCloudSize: 5_000_000_000)
        vm.selectedFiles = ["/iCloud/a", "/iCloud/b", "/iCloud/c"]

        await vm.executeEviction()

        if case let .completed(files, bytes, errors) = vm.flowState {
            XCTAssertEqual(files, 3)
            XCTAssertEqual(bytes, 5_000_000_000)
            XCTAssertEqual(errors, ["one path failed"],
                           "Engine errors must surface in completed.errors — eviction is non-throwing precisely so partial-success batches still report what failed")
        } else {
            XCTFail("Expected .completed, got \(vm.flowState)")
        }
    }

    // MARK: - Reset / dismiss

    func testRestartFlow_clearsScanResult_selection_andExpansion() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(providers: [], totalCloudSize: 0)
        vm.selectedFiles = ["/iCloud/x"]
        vm.expandedProvider = "iCloud Drive"
        vm.flowState = .completed(filesEvicted: 1, bytesFreed: 100, errors: [])

        vm.restartFlow()

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        XCTAssertNil(vm.expandedProvider,
                     "Expanded provider must clear on restartFlow — keeping it across scans would auto-expand a panel for a provider the next scan might not even return")
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testRequestEvict_opensConfirmationDialog() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())

        vm.requestEvict()

        XCTAssertTrue(vm.showEvictConfirmation)
    }

    func testDismissICloudWarning() {
        let vm = CloudCleanupViewModel(engine: MockEmeraldEngine())
        XCTAssertTrue(vm.showICloudWarning)

        vm.dismissICloudWarning()

        XCTAssertFalse(vm.showICloudWarning)
    }

    // MARK: - Fixture helpers

    private func makeFile(path: String, size: UInt64, evictable: Bool, ageDays: UInt64 = 30) -> FfiCloudFile {
        FfiCloudFile(
            path: path,
            size: size,
            provider: "stub",
            isEvictable: evictable,
            syncState: "synced",
            ageDays: ageDays
        )
    }

    private func makeProvider(
        name: String,
        rootPath: String,
        largeFiles: [FfiCloudFile] = [],
        oldFiles: [FfiCloudFile] = []
    ) -> FfiCloudProviderSummary {
        FfiCloudProviderSummary(
            provider: name,
            rootPath: rootPath,
            totalFiles: UInt64(largeFiles.count + oldFiles.count),
            totalSize: UInt64((largeFiles + oldFiles).reduce(0) { $0 + Int($1.size) }),
            evictableFiles: UInt64((largeFiles + oldFiles).filter { $0.isEvictable }.count),
            evictableSize: UInt64((largeFiles + oldFiles).filter { $0.isEvictable }.reduce(0) { $0 + Int($1.size) }),
            largeFiles: largeFiles,
            oldFiles: oldFiles
        )
    }

    private func makeResult(providers: [FfiCloudProviderSummary], totalCloudSize: UInt64) -> FfiCloudScanResult {
        FfiCloudScanResult(
            providers: providers,
            totalCloudSize: totalCloudSize,
            totalEvictableSize: 0,
            totalLargeFiles: UInt64(providers.reduce(0) { $0 + $1.largeFiles.count }),
            totalOldFiles: UInt64(providers.reduce(0) { $0 + $1.oldFiles.count }),
            scanDurationMs: 0
        )
    }
}
