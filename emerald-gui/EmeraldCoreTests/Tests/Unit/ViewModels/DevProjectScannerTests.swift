import XCTest
@testable import EmeraldCore
@preconcurrency import EmeraldRustFFI

/// Dev Junk › Projects. Catalog and activity cases follow Purge's own tests
/// (PurgeTests/ProjectArtifactCatalogTests, ProjectActivityPolicyTests, ProjectMarkerTests,
/// commit 7ef6695, MIT); scope, link and selection cases cover Emerald's sandbox contract.
final class DevProjectScannerTests: XCTestCase {
    private var root: URL!
    private let old = Date(timeIntervalSinceNow: -400 * 24 * 3600)

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("devprojects-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func file(_ relative: String, bytes: Int = 0) throws {
        let url = root.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 1, count: bytes).write(to: url)
    }

    private func folder(_ relative: String) throws {
        try FileManager.default.createDirectory(at: root.appendingPathComponent(relative), withIntermediateDirectories: true)
    }

    /// Makes everything under `relative` look untouched for over a year (deepest first, so
    /// a parent's date is set after its children are written).
    private func age(_ relative: String = "") throws {
        let base = relative.isEmpty ? root! : root.appendingPathComponent(relative)
        let all = (FileManager.default.enumerator(at: base, includingPropertiesForKeys: nil)?.allObjects as? [URL] ?? []) + [base]
        for url in all.sorted(by: { $0.pathComponents.count > $1.pathComponents.count }) {
            try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: url.path)
        }
    }

    private func scan(staleDays: Int = 180, live: ProjectActivityPolicy.LiveContext = .none) -> DevProjectScanResult {
        DevProjectScanner.scan(root: root, options: .init(staleDays: staleDays), live: live)
    }

    // MARK: Catalog (Purge)

    func testEveryRuleNeedsEvidenceOfARealProject() {
        for rule in ProjectArtifactCatalog.rules {
            XCTAssertFalse(rule.rootMarkers.isEmpty && rule.rootMarkerExtensions.isEmpty, rule.folder)
        }
    }

    func testGameEnginesAndTerraformAreCheckFirst() {
        for rule in ProjectArtifactCatalog.rules where [.unity, .unreal, .terraform].contains(rule.projectType) {
            XCTAssertEqual(rule.level, .checkFirst, rule.folder)
        }
    }

    func testTerraformFolderHoldingStateIsRefusedButPluginsOnlyIsOffered() throws {
        try file("infra/main.tf")
        try file("infra/.terraform/providers/p")
        XCTAssertEqual(DevProjectScanner.collectArtifacts(projectRoot: root.appendingPathComponent("infra"), types: [.terraform]).count, 1)
        try file("infra/.terraform/terraform.tfstate")
        XCTAssertTrue(DevProjectScanner.collectArtifacts(projectRoot: root.appendingPathComponent("infra"), types: [.terraform]).isEmpty)
    }

    func testAFolderNamedLikeAnArtifactNeedsItsProjectMarker() throws {
        try file("loose/target/debug/a")
        try file("loose/README.md")
        try age()
        XCTAssertTrue(scan().groups.isEmpty, "a bare target folder is not a Rust build")
    }

    // MARK: Discovery

    func testProjectsAreGroupedWithTheirArtifactsLargestFirst() throws {
        try file("web/package.json")
        try file("web/package-lock.json")
        try file("web/node_modules/left-pad/index.js", bytes: 40_000)
        try file("web/.next/cache/x", bytes: 4_000)
        try file("tool/Cargo.toml")
        try file("tool/target/release/bin", bytes: 90_000)
        try age()

        let result = scan()

        XCTAssertEqual(result.groups.map(\.displayName), ["tool", "web"])
        let web = try XCTUnwrap(result.groups.first { $0.displayName == "web" })
        XCTAssertEqual(web.artifacts.map(\.folder), ["node_modules", ".next"])
        XCTAssertEqual(web.inferredTypes, [.node])
        XCTAssertTrue(web.artifacts.allSatisfy { $0.safety == .safe && $0.checkFirstReason == nil })
        XCTAssertEqual(web.artifacts.first?.reinstallCommand, "cd \"\(root.appendingPathComponent("web").path)\" && npm install")
        XCTAssertGreaterThanOrEqual(web.totalBytes, 44_000)
    }

    func testTheWalkNeverEntersArtifactsDotFoldersOrLinks() throws {
        try file("app/package.json")
        try file("app/node_modules/dep/package.json")
        try file("app/node_modules/dep/node_modules/x/a", bytes: 10)
        try file(".hidden/package.json")
        try file(".hidden/node_modules/a", bytes: 10)
        let outside = FileManager.default.temporaryDirectory.appendingPathComponent("devprojects-outside-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: outside) }
        try FileManager.default.createDirectory(at: outside.appendingPathComponent("node_modules"), withIntermediateDirectories: true)
        try Data([1]).write(to: outside.appendingPathComponent("package.json"))
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent("linked"), withDestinationURL: outside)
        try file("linkedmodules/package.json")
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent("linkedmodules/node_modules"),
                                                   withDestinationURL: outside.appendingPathComponent("node_modules"))
        try age()

        let result = scan()

        XCTAssertEqual(result.groups.map(\.displayName), ["app"])
        XCTAssertEqual(result.groups.first?.artifacts.map(\.folder), ["node_modules"])
    }

    // MARK: Activity and use (Purge's policy)

    /// Stage45 (12/1 defect 2-6): the scan keeps every project with when it last changed; the
    /// period hides recent ones on screen, and Show all holds them at Check first, with no rescan.
    func testRecentlyChangedProjectsAreHiddenUnlessShowAllHoldsThemAtCheckFirst() throws {
        try file("fresh/package.json")
        try file("fresh/node_modules/a", bytes: 10)

        let scanned = scan()
        XCTAssertEqual(scanned.groups.map(\.displayName), ["fresh"], "the scan keeps it, with when it changed")
        XCTAssertNotNil(scanned.groups.first?.lastActivity)

        let sixMonths = DevProjectsViewModel.applying(period: 180, to: scanned)
        XCTAssertTrue(sixMonths.groups.isEmpty)
        XCTAssertEqual(sixMonths.skippedRecent, 1)

        let all = DevProjectsViewModel.applying(period: 0, to: scanned)
        XCTAssertEqual(all.groups.first?.safety, .checkFirst)
        XCTAssertEqual(all.groups.first?.checkFirstReason, .usedRecently)
    }

    func testAProjectTooBigToCheckIsOfferedOnlyAsCheckFirst() throws {
        try file("big/package.json")
        try file("big/node_modules/a", bytes: 10)
        for index in 0..<30 { try file("big/src/f\(index).js") }
        try age()
        var options = DevProjectScanner.Options()
        options.activityEntryLimit = 5

        let result = DevProjectScanner.scan(root: root, options: options, live: .none)

        XCTAssertEqual(result.groups.first?.checkFirstReason, .tooBigToCheck)
        XCTAssertEqual(result.groups.first?.safety, .checkFirst)
    }

    func testProjectsInUseAreNeverOffered() throws {
        try file("locked/package.json")
        try file("locked/node_modules/a", bytes: 10)
        try file("locked/.git/HEAD")
        try file("locked/.git/index.lock")
        try file("busy/Cargo.toml")
        try file("busy/target/a", bytes: 10)
        try age()

        let result = scan(live: .init(workingDirectories: [root.appendingPathComponent("busy/src").path]))

        XCTAssertTrue(result.groups.isEmpty)
        XCTAssertEqual(result.skippedInUse, 2)
        XCTAssertTrue(result.processCheckAvailable)
        XCTAssertFalse(scan(live: .init(workingDirectories: nil)).processCheckAvailable,
                       "unreadable processes are reported, not read as 'none in use'")
    }

    func testGitMetadataAboveTheChosenFolderIsNeverRead() throws {
        try file(".git/index.lock")
        try file("repo/app/package.json")
        try file("repo/app/node_modules/a", bytes: 10)
        try age()
        let chosen = root.appendingPathComponent("repo")

        let result = DevProjectScanner.scan(root: chosen, options: .init(), live: .none)

        XCTAssertEqual(result.groups.map(\.displayName), ["app"], "a lock above the chosen folder is outside the grant")
        XCTAssertNil(ProjectActivityPolicy.gitDirectory(forProject: chosen.appendingPathComponent("app"), scopeRoot: chosen))
    }

    func testAFolderTooLargeToMeasureFullyIsHeldAtCheckFirst() throws {
        try file("web/package.json")
        try file("web/node_modules/a/x.js", bytes: 10)
        try file("web/node_modules/b/y.js", bytes: 10)
        try age()
        var options = DevProjectScanner.Options()
        options.sizeEntryLimit = 1
        let artifact = try XCTUnwrap(DevProjectScanner.scan(root: root, options: options, live: .none)
            .groups.first?.artifacts.first)
        XCTAssertTrue(artifact.sizeIsLowerBound)
        XCTAssertEqual(artifact.safety, .checkFirst)
        XCTAssertEqual(artifact.checkFirstReason, .sizeNotMeasured)
    }

    func testSizesAreLowerBoundsWhenTheWalkStops() throws {
        try file("s/a", bytes: 1_000)
        try file("s/b", bytes: 1_000)
        let full = DevProjectScanner.directorySize(root.appendingPathComponent("s"), entryLimit: 10)
        XCTAssertTrue(full.complete)
        XCTAssertGreaterThanOrEqual(full.bytes, 2_000)
        XCTAssertFalse(DevProjectScanner.directorySize(root.appendingPathComponent("s"), entryLimit: 1).complete)
    }
}

@MainActor
final class DevProjectsViewModelTests: XCTestCase {
    nonisolated private static func group(_ name: String, folders: [String]) -> ProjectGroup {
        let projectRoot = URL(fileURLWithPath: "/synthetic/\(name)")
        return ProjectGroup(displayName: name, rootPath: projectRoot, inferredTypes: [.node], artifacts: folders.map {
            ProjectCacheArtifact(kind: .nodeModules, folder: $0, path: projectRoot.appendingPathComponent($0),
                                 projectRoot: projectRoot, sizeBytes: 100, sizeIsLowerBound: false, lastModified: nil,
                                 safety: .safe, checkFirstReason: nil, reinstallCommand: nil)
        })
    }

    private func loaded(_ groups: [ProjectGroup], engine: DevProjectsViewModel.Engine = EngineRecorder().engine)
        async -> DevProjectsViewModel {
        let root = URL(fileURLWithPath: "/synthetic")
        let model = DevProjectsViewModel(scanner: { _, _ in DevProjectScanResult(root: root, groups: groups) }, engine: engine)
        model.scan(grantID: "grant")
        for _ in 0..<100 where model.phase != .loaded { await Task.yield() }
        return model
    }

    func testNothingIsSelectedAndAProjectCheckboxSelectsAllItsFolders() async {
        let web = Self.group("web", folders: ["node_modules", ".next"])
        let model = await loaded([web])
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertTrue(model.selectedIDs.isEmpty)

        model.toggle(web.artifacts[0])
        XCTAssertEqual(model.selection(of: web), .some)
        model.toggle(web)
        XCTAssertEqual(model.selection(of: web), .all)
        model.toggle(web)
        XCTAssertEqual(model.selection(of: web), .none)
    }

    func testReviewShowsTheEngineAdmissionAndCancelMovesNothing() async {
        let web = Self.group("web", folders: ["node_modules", ".next"])
        let recorder = EngineRecorder(entries: [.init(candidateId: "c1", logicalSize: 5, refusal: nil, deletesAtOnce: true),
                                                .init(candidateId: nil, logicalSize: 0, refusal: .protected, deletesAtOnce: true)])
        let model = await loaded([web], engine: recorder.engine)
        await model.openReview()
        XCTAssertNil(model.review, "nothing selected, nothing to review")

        model.toggle(web)
        await model.openReview()
        XCTAssertEqual(recorder.reviewed, [["web/node_modules", "web/.next"]])
        XCTAssertEqual(model.review?.items.map(\.refusal), [nil, .protected])
        XCTAssertEqual(model.review?.movable.map(\.candidateID), ["c1"])
        XCTAssertEqual(model.review?.movableBytes, 5, "only the folders that will move, at the engine's size")
        model.toggle(web.artifacts[1])
        XCTAssertEqual(model.review?.items.count, 2, "the review is frozen")

        model.cancelReview()
        XCTAssertNil(model.review)
        XCTAssertEqual(recorder.moves, [])
        XCTAssertEqual(model.selectedIDs.count, 1, "Cancel keeps the selection")
    }

    /// The review is the one confirmation: its button cleans at once, and only once.
    func testTheReviewsButtonCleansAtOnceAndRunsOnce() async {
        let web = Self.group("web", folders: ["node_modules"])
        let recorder = EngineRecorder(entries: [.init(candidateId: "c1", logicalSize: 5, refusal: nil, deletesAtOnce: true)])
        let model = await loaded([web], engine: recorder.engine)
        model.toggle(web)
        XCTAssertNil(model.confirmMove(), "nothing moves without a review")
        XCTAssertEqual(recorder.moves, [])

        await model.openReview()
        let first = model.confirmMove()
        XCTAssertNotNil(first, "no second confirmation after the review")
        XCTAssertNil(model.confirmMove(), "a second click does nothing")
        await first?.value
        XCTAssertEqual(recorder.moves, ["grant|review-1|c1|"], "Safe to clean: deleted at once")
        XCTAssertEqual(model.phase, .completed)
        XCTAssertEqual(model.summary?.filesDeleted, 1)
        XCTAssertEqual(model.summary?.controlledOutcome?.terminal, .completed)
        XCTAssertTrue(model.selectedIDs.isEmpty)
    }

    /// Build output comes back: Safe folders within the bound are deleted at once; a Check first
    /// folder, or one too large to delete at once, goes to the Trash.
    func testSafeFoldersAreDeletedAtOnceAndTheRestGoToTheTrash() async {
        let root = URL(fileURLWithPath: "/synthetic/web")
        func artifact(_ folder: String, _ safety: ProjectArtifactSafety) -> ProjectCacheArtifact {
            ProjectCacheArtifact(kind: .nodeModules, folder: folder, path: root.appendingPathComponent(folder),
                                 projectRoot: root, sizeBytes: 100, sizeIsLowerBound: false, lastModified: nil,
                                 safety: safety, checkFirstReason: nil, reinstallCommand: nil)
        }
        let web = ProjectGroup(displayName: "web", rootPath: root, inferredTypes: [.node],
                               artifacts: [artifact("node_modules", .safe), artifact(".next", .safe),
                                           artifact(".turbo", .checkFirst)])
        let recorder = EngineRecorder(entries: [
            .init(candidateId: "small", logicalSize: 5, refusal: nil, deletesAtOnce: true),
            .init(candidateId: "large", logicalSize: 5, refusal: nil, deletesAtOnce: false),
            .init(candidateId: "check", logicalSize: 5, refusal: nil, deletesAtOnce: true)])
        let model = await loaded([web], engine: recorder.engine)
        model.toggle(web)
        await model.openReview()
        XCTAssertEqual(model.review?.mode, .mixed)
        XCTAssertEqual(model.review?.deletedCount, 1)
        await model.confirmMove()?.value
        XCTAssertEqual(recorder.moves, ["grant|review-1|small|large,check"])
    }

    func testAProjectInUseAtConfirmationIsNotMoved() async {
        let web = Self.group("web", folders: ["node_modules"])
        let recorder = EngineRecorder(entries: [.init(candidateId: "c1", logicalSize: 5, refusal: nil, deletesAtOnce: true)])
        let model = await loaded([web], engine: recorder.engine)
        model.toggle(web)
        await model.openReview()
        recorder.busy = true
        XCTAssertNil(model.confirmMove())
        XCTAssertEqual(recorder.moves, [])
        XCTAssertNil(model.review)
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertNotNil(model.notice)
    }

    func testStoppingAReviewCheckDiscardsItAndKeepsTheSelection() async {
        let web = Self.group("web", folders: ["node_modules"])
        let recorder = EngineRecorder(entries: [.init(candidateId: "c1", logicalSize: 5, refusal: nil, deletesAtOnce: true)])
        recorder.waitForCancel = true
        let model = await loaded([web], engine: recorder.engine)
        model.toggle(web)
        async let review: Void = model.openReview()
        for _ in 0..<100 where model.phase != .checking { await Task.yield() }
        XCTAssertEqual(model.phase, .checking)
        model.stop()
        await review
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertNil(model.review, "a stopped check never becomes a review")
        XCTAssertEqual(model.selectedIDs.count, 1)
    }

    func testUnknownProcessStateKeepsFoldersOutOfTheEngineReview() async {
        let web = Self.group("web", folders: ["node_modules"])
        let recorder = EngineRecorder(entries: [])
        recorder.busy = nil
        let model = await loaded([web], engine: recorder.engine)
        model.toggle(web)
        await model.openReview()
        XCTAssertEqual(recorder.reviewed, [])
        XCTAssertEqual(model.review?.items.map(\.refusal), [.unverifiable])
        XCTAssertEqual(model.review?.movable.count, 0)
    }

    func testAPartialReceiptIsReportedAsPartial() async {
        let web = Self.group("web", folders: ["node_modules", ".next"])
        let recorder = EngineRecorder(entries: [.init(candidateId: "c1", logicalSize: 5, refusal: nil, deletesAtOnce: true),
                                                .init(candidateId: "c2", logicalSize: 2, refusal: nil, deletesAtOnce: true)])
        recorder.terminal = .partial
        let model = await loaded([web], engine: recorder.engine)
        model.toggle(web)
        await model.openReview()
        await model.confirmMove()?.value
        XCTAssertEqual(recorder.moves, ["grant|review-1|c1,c2|"])
        XCTAssertEqual(model.summary?.controlledOutcome?.terminal, .partial)
        XCTAssertEqual(model.summary?.filesDeleted, 1)
        XCTAssertEqual(model.summary?.plannedFiles, 2)
        XCTAssertEqual(model.summary?.errors, [String(localized: "devprojects.result.partial")],
                       "the engine's English detail is replaced by the localized project wording")
    }

    func testFoldersKeptUnderTheScannedFolderAreListedUntilMarkedRestored() async {
        let recorder = EngineRecorder()
        recorder.records = [
            FfiCleanupRecovery(id: "kept", originalPath: "/synthetic/web/node_modules",
                               recoveryPath: "/synthetic/web/.emerald-stage-0a/node_modules", recordedAt: 1),
            FfiCleanupRecovery(id: "elsewhere", originalPath: "/other/app/target",
                               recoveryPath: "/other/app/.emerald-stage-0b/target", recordedAt: 2),
        ]
        let model = await loaded([Self.group("web", folders: ["node_modules"])], engine: recorder.engine)
        for _ in 0..<100 where model.recoveries.isEmpty { await Task.yield() }
        XCTAssertEqual(model.recoveries.map(\.id), ["kept"])

        await model.resolve(model.recoveries[0])
        XCTAssertEqual(recorder.resolved, ["kept"])
        XCTAssertTrue(model.recoveries.isEmpty)
    }

    func testAResultFromAReplacedScanIsIgnored() async {
        let gate = AsyncStream<Void>.makeStream()
        let calls = Counter()
        let model = DevProjectsViewModel(scanner: { grantID, _ in
            if calls.next() == 1 { for await _ in gate.stream { break } }
            return DevProjectScanResult(groups: [Self.group(grantID, folders: ["node_modules"])])
        })
        model.scan(grantID: "first")
        model.scan(grantID: "second")
        for _ in 0..<100 where model.phase != .loaded { await Task.yield() }
        gate.continuation.yield()
        for _ in 0..<100 { await Task.yield() }

        XCTAssertEqual(model.result.groups.map(\.displayName), ["second"])
    }

    func testSearchAndSortWorkOnNamePathAndType() async {
        let model = await loaded([Self.group("alpha", folders: ["a"]), Self.group("beta", folders: ["a", "b"])])
        model.sortOrder = .name
        XCTAssertEqual(model.visibleGroups.map(\.displayName), ["alpha", "beta"])
        model.sortOrder = .size
        XCTAssertEqual(model.visibleGroups.map(\.displayName), ["beta", "alpha"])
        model.searchText = "alp"
        XCTAssertEqual(model.visibleGroups.map(\.displayName), ["alpha"])
    }
}

/// Records engine calls; `busy` is the process check (nil: could not be read).
private final class EngineRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private let entries: [FfiDevProjectEntry]
    private var _reviewed: [[String]] = []
    private var _moves: [String] = []
    private var _busy: Bool? = false
    private var _resolved: [String] = []
    var terminal: FfiSystemJunkCleanupTerminal = .completed
    var records: [FfiCleanupRecovery] = []
    /// The review returns only after its token is cancelled.
    var waitForCancel = false

    init(entries: [FfiDevProjectEntry] = []) { self.entries = entries }

    var reviewed: [[String]] { lock.withLock { _reviewed } }
    var moves: [String] { lock.withLock { _moves } }
    var resolved: [String] { lock.withLock { _resolved } }
    var busy: Bool? {
        get { lock.withLock { _busy } }
        set { lock.withLock { _busy = newValue } }
    }

    var engine: DevProjectsViewModel.Engine {
        DevProjectsViewModel.Engine(
            review: { [self] _, paths, _, cancel in
                if waitForCancel { while !cancel.isCancelled() { await Task.yield() } }
                lock.withLock { _reviewed.append(paths) }
                return FfiDevProjectReview(reviewId: "review-1", entries: entries,
                                           cleanupAvailable: entries.contains { $0.candidateId != nil })
            },
            move: { [self] grantID, reviewID, deleteIDs, trashIDs, _ in
                let ids = deleteIDs + trashIDs
                lock.withLock { _moves.append([grantID, reviewID, deleteIDs.joined(separator: ","),
                                               trashIDs.joined(separator: ",")].joined(separator: "|")) }
                let moved = UInt64(terminal == .completed ? ids.count : ids.count - 1)
                return FfiSystemJunkCleanupResult(summary: FfiCleanupResult(filesDeleted: moved,
                    plannedFiles: UInt64(ids.count), isDryRun: false, bytesFreed: 0, logicalBytesRemoved: moved * 5,
                    availableCapacityDelta: 0, availableCapacityMeasured: false, bytesReadyToReclaim: moved * 5,
                    mode: .trash, errors: terminal == .completed ? [] : ["Selected Project folder cleanup stopped"],
                    durationSecs: 0.01),
                    terminal: terminal, failedFiles: UInt64(ids.count) - moved, notAttemptedFiles: 0, failureReason: nil)
            },
            busyProjects: { [self] roots in busy.map { $0 ? Set(roots) : [] } },
            recoveries: { [self] in records },
            resolveRecovery: { [self] id in lock.withLock { _resolved.append(id) }; return true })
    }
}

private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0
    func next() -> Int { lock.withLock { value += 1; return value } }
}
