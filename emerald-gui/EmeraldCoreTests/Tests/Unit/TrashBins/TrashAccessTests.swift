import Foundation
import SwiftUI
import XCTest
@testable import EmeraldCore

private enum TrashAccessTestFailure: Error {
    case denied
}

private struct FixedTrashRootProvider: TrashRootProviding {
    let url: URL

    func suggestedRoot() throws -> URL { url }
}

private final class RecordingTrashRootValidator: TrashRootValidating, @unchecked Sendable {
    private let lock = NSLock()
    private let allowedURL: URL
    private var validatedURLs: [URL] = []

    init(allowedURL: URL) {
        self.allowedURL = allowedURL
    }

    var validationCount: Int { lock.withLock { validatedURLs.count } }

    func validateCurrentUserTrash(_ url: URL) throws {
        lock.withLock { validatedURLs.append(url) }
        guard url.standardizedFileURL == allowedURL.standardizedFileURL else {
            throw TrashAccessError.invalidRoot
        }
    }
}

private final class RecordingTrashCounter: TrashItemCounting, @unchecked Sendable {
    private let lock = NSLock()
    private let result: Result<Int, Error>
    private var countedURLs: [URL] = []

    init(result: Result<Int, Error>) {
        self.result = result
    }

    var count: Int { lock.withLock { countedURLs.count } }

    func countImmediateChildren(at url: URL) async throws -> Int {
        lock.withLock { countedURLs.append(url) }
        return try result.get()
    }
}

private final class MemoryBookmarkPersistence: BookmarkRegistryPersisting, @unchecked Sendable {
    private let lock = NSLock()
    private var value: Data?
    private(set) var saveCount = 0
    var saveError: Error?

    init(value: Data? = nil) {
        self.value = value
    }

    func loadRegistryData() throws -> Data? {
        lock.withLock { value }
    }

    func saveRegistryData(_ data: Data?) throws {
        try lock.withLock {
            if let saveError { throw saveError }
            saveCount += 1
            value = data
        }
    }
}

private final class PathBookmarkCodec: SecurityScopedBookmarkCoding, @unchecked Sendable {
    private let lock = NSLock()
    var isStale = false
    private(set) var createCount = 0
    private(set) var resolveCount = 0

    func createBookmark(for url: URL) throws -> Data {
        lock.withLock { createCount += 1 }
        return Data(url.path.utf8)
    }

    func resolveBookmark(_ data: Data) throws -> BookmarkResolution {
        let stale = lock.withLock { () -> Bool in
            resolveCount += 1
            return isStale
        }
        guard let path = String(data: data, encoding: .utf8) else {
            throw TrashAccessTestFailure.denied
        }
        return BookmarkResolution(
            url: URL(fileURLWithPath: path, isDirectory: true),
            isStale: stale
        )
    }
}

private final class RecordingScopeAccess: SecurityScopedResourceAccessing, @unchecked Sendable {
    private let lock = NSLock()
    private let startResult: Bool
    private var starts: [URL] = []
    private var stops: [URL] = []

    init(startResult: Bool = true) {
        self.startResult = startResult
    }

    var startCount: Int { lock.withLock { starts.count } }
    var stopCount: Int { lock.withLock { stops.count } }

    func startAccessing(_ url: URL) -> Bool {
        lock.withLock { starts.append(url) }
        return startResult
    }

    func stopAccessing(_ url: URL) {
        lock.withLock { stops.append(url) }
    }
}

private final class FakeTrashAccessService: TrashAccessServicing, @unchecked Sendable {
    private let lock = NSLock()
    var saveResult: Result<TrashAccessSnapshot, Error>
    var checkResults: [Result<TrashAccessSnapshot, Error>]
    private(set) var saveCalls: [URL] = []
    private(set) var checkCount = 0
    private(set) var forgetCount = 0

    init(
        saveResult: Result<TrashAccessSnapshot, Error> = .failure(TrashAccessError.accessDenied),
        checkResults: [Result<TrashAccessSnapshot, Error>] = []
    ) {
        self.saveResult = saveResult
        self.checkResults = checkResults
    }

    func suggestedRoot() throws -> URL {
        URL(fileURLWithPath: "/Users/test/.Trash", isDirectory: true)
    }

    func saveSelection(_ url: URL) async throws -> TrashAccessSnapshot {
        let result = lock.withLock { () -> Result<TrashAccessSnapshot, Error> in
            saveCalls.append(url)
            return saveResult
        }
        return try result.get()
    }

    func checkSavedAccess() async throws -> TrashAccessSnapshot {
        let result = lock.withLock { () -> Result<TrashAccessSnapshot, Error> in
            checkCount += 1
            return checkResults.isEmpty
                ? .failure(TrashAccessError.noSavedAccess)
                : checkResults.removeFirst()
        }
        return try result.get()
    }

    func forgetAccess() throws {
        lock.withLock { forgetCount += 1 }
    }
}

private final class SuspendingTrashAccessService: TrashAccessServicing, @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<TrashAccessSnapshot, Error>?
    private(set) var checkCount = 0

    func suggestedRoot() throws -> URL {
        URL(fileURLWithPath: "/Users/test/.Trash", isDirectory: true)
    }

    func saveSelection(_ url: URL) async throws -> TrashAccessSnapshot {
        throw TrashAccessError.accessDenied
    }

    func checkSavedAccess() async throws -> TrashAccessSnapshot {
        lock.withLock { checkCount += 1 }
        return try await withCheckedThrowingContinuation { continuation in
            lock.withLock { self.continuation = continuation }
        }
    }

    func forgetAccess() throws {}

    func resume(with snapshot: TrashAccessSnapshot) {
        let pending = lock.withLock { () -> CheckedContinuation<TrashAccessSnapshot, Error>? in
            defer { continuation = nil }
            return continuation
        }
        pending?.resume(returning: snapshot)
    }
}

@MainActor
private final class FakeTrashPicker: FolderSelectionProviding {
    var result: FolderSelectionOutcome
    private(set) var selectionCount = 0

    init(result: FolderSelectionOutcome) {
        self.result = result
    }

    func selectFolder() async -> FolderSelectionOutcome {
        selectionCount += 1
        return result
    }
}

@MainActor
private final class SuspendingTrashPicker: FolderSelectionProviding {
    private(set) var selectionCount = 0
    private var continuation: CheckedContinuation<FolderSelectionOutcome, Never>?

    func selectFolder() async -> FolderSelectionOutcome {
        selectionCount += 1
        return await withCheckedContinuation { continuation = $0 }
    }

    func resume(with result: FolderSelectionOutcome) {
        let pending = continuation
        continuation = nil
        pending?.resume(returning: result)
    }
}

@MainActor
private final class FakeTrashSettingsOpener: TrashSettingsOpening {
    let result: Bool
    private(set) var openCount = 0

    init(result: Bool) {
        self.result = result
    }

    func openFullDiskAccessSettings() -> Bool {
        openCount += 1
        return result
    }
}

@MainActor
private final class SuspendingPanelHandler {
    private(set) var callCount = 0
    private var continuation: CheckedContinuation<FolderSelectionOutcome, Never>?

    func select() async -> FolderSelectionOutcome {
        callCount += 1
        return await withCheckedContinuation { continuation = $0 }
    }

    func resume(with result: FolderSelectionOutcome) {
        let pending = continuation
        continuation = nil
        pending?.resume(returning: result)
    }
}

@MainActor
final class TrashAccessTests: XCTestCase {
    private let selectedURL = URL(fileURLWithPath: "/Users/test/.Trash", isDirectory: true)
    private let snapshot = TrashAccessSnapshot(displayPath: "~/.Trash", itemCount: 3)

    func testIdleGuidanceNamesTheExistingFolderActionInAllSevenLocales() throws {
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let url = SourceContractResources.root.appendingPathComponent("EmeraldCore/Resources/\(locale).lproj/Localizable.strings")
            let values = try XCTUnwrap(PropertyListSerialization.propertyList(from: Data(contentsOf: url), format: nil) as? [String: String])
            let action = try XCTUnwrap(values["trashAccess.action.choose"])
            let guidance = try XCTUnwrap(values["trashAccess.status.idle.detail"])
            XCTAssertTrue(guidance.contains(action), "\(locale): initial guidance must name the visible folder action, not require broad privacy access first")
        }
    }

    func testPermissionAndReadOnlyLimitsUseReadableSemanticColors() throws {
        let url = SourceContractResources.root.appendingPathComponent("EmeraldCore/Features/Cleanup/TrashAccessView.swift")
        let source = try String(contentsOf: url, encoding: .utf8)
        XCTAssertFalse(source.contains(".foregroundStyle(Theme.textTertiary)"), "Permission scope is required reading, not a placeholder")
        XCTAssertFalse(source.contains(".fill(Theme.surfaceTertiary)"), "The under-page gray obscures the read-only limit in Light appearance")
        for name in [NSAppearance.Name.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua] {
            var contrast: Double?
            try XCTUnwrap(NSAppearance(named: name)).performAsCurrentDrawingAppearance {
                func luminance(_ rgb: NSColor) -> Double {
                    let c = [rgb.redComponent, rgb.greenComponent, rgb.blueComponent].map { Double($0) }
                    let linear = c.map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
                    return zip(linear, [0.2126, 0.7152, 0.0722]).map(*).reduce(0, +)
                }
                guard let foregroundColor = NSColor(Theme.textSecondary).usingColorSpace(.sRGB),
                      let backgroundColor = NSColor(Theme.surfaceSecondary).usingColorSpace(.sRGB) else { return }
                let foreground = luminance(foregroundColor)
                let background = luminance(backgroundColor)
                contrast = (max(foreground, background) + 0.05) / (min(foreground, background) + 0.05)
            }
            XCTAssertGreaterThanOrEqual(try XCTUnwrap(contrast), 4.5, name.rawValue)
        }
    }

    func testOpeningSettingsDoesNotGrantOrReadAccess() {
        let service = FakeTrashAccessService()
        let settings = FakeTrashSettingsOpener(result: true)
        let model = makeModel(service: service, settings: settings)

        model.openSettings()

        XCTAssertEqual(settings.openCount, 1)
        XCTAssertEqual(service.checkCount, 0)
        XCTAssertTrue(service.saveCalls.isEmpty)
        XCTAssertNil(model.snapshot)
        XCTAssertEqual(model.state, .idle)
    }

    func testFailedSettingsLaunchShowsManualGuidance() {
        let model = makeModel(settings: FakeTrashSettingsOpener(result: false))

        model.openSettings()

        XCTAssertEqual(model.state, .settingsOpenFailed)
        XCTAssertNil(model.snapshot)
    }

    func testReadDenialNeverBecomesZeroItemSuccess() async {
        let service = FakeTrashAccessService(checkResults: [.failure(TrashAccessError.accessDenied)])
        let model = makeModel(service: service)

        await model.checkAccess()

        XCTAssertNil(model.snapshot)
        XCTAssertFalse(model.isBusy)
        XCTAssertEqual(model.state, .accessFailed)
    }

    func testFailedRecheckClearsPreviousReadableSnapshot() async {
        let service = FakeTrashAccessService(checkResults: [
            .success(snapshot),
            .failure(TrashAccessError.accessDenied),
        ])
        let model = makeModel(service: service)

        await model.checkAccess()
        XCTAssertEqual(model.snapshot, snapshot)

        await model.checkAccess()

        XCTAssertNil(model.snapshot)
        XCTAssertEqual(model.state, .accessFailed)
    }

    func testCancelledPickerDoesNotReadOrSave() async {
        let service = FakeTrashAccessService(saveResult: .success(snapshot))
        let picker = FakeTrashPicker(result: .cancelled)
        let model = makeModel(service: service, picker: picker)

        await model.chooseAndCheck()

        XCTAssertEqual(picker.selectionCount, 1)
        XCTAssertTrue(service.saveCalls.isEmpty)
        XCTAssertEqual(service.checkCount, 0)
        XCTAssertEqual(model.state, .cancelled)
        XCTAssertNil(model.snapshot)
    }

    func testOverlappingSavedChecksCoalesceAndSettingsStaysGuarded() async {
        let service = SuspendingTrashAccessService()
        let settings = FakeTrashSettingsOpener(result: true)
        let model = makeModel(service: service, settings: settings)

        let first = Task { await model.checkAccess() }
        while service.checkCount == 0 { await Task.yield() }
        let second = Task { await model.checkAccess() }
        model.openSettings()
        await second.value

        XCTAssertEqual(service.checkCount, 1)
        XCTAssertEqual(settings.openCount, 0)
        XCTAssertTrue(model.isBusy)

        service.resume(with: snapshot)
        await first.value
        XCTAssertEqual(model.snapshot, snapshot)
    }

    func testOverlappingChooseRequestsPresentOnlyOnePicker() async {
        let picker = SuspendingTrashPicker()
        let service = FakeTrashAccessService(saveResult: .success(snapshot))
        let model = makeModel(service: service, picker: picker)

        let first = Task { await model.chooseAndCheck() }
        while picker.selectionCount == 0 { await Task.yield() }
        let second = Task { await model.chooseAndCheck() }
        await second.value

        XCTAssertEqual(picker.selectionCount, 1)
        picker.resume(with: .cancelled)
        await first.value
    }

    func testOpenPanelPickerUsesOneSharedPresentationAcrossInstances() async {
        let handler = SuspendingPanelHandler()
        let firstPicker = OpenPanelFolderPicker(selectionHandler: { await handler.select() })
        let secondPicker = OpenPanelFolderPicker(selectionHandler: { .selected(self.selectedURL) })

        let first = Task { await firstPicker.selectFolder() }
        while handler.callCount == 0 { await Task.yield() }
        let secondResult = await secondPicker.selectFolder()

        XCTAssertEqual(secondResult, .cancelled)
        XCTAssertEqual(handler.callCount, 1)

        handler.resume(with: .cancelled)
        let firstResult = await first.value
        XCTAssertEqual(firstResult, .cancelled)
    }

    func testWrongRootIsRejectedBeforeCountBookmarkOrStore() async {
        let expectedRoot = URL(fileURLWithPath: "/Users/test/.Trash", isDirectory: true)
        let wrongRoot = URL(fileURLWithPath: "/tmp/.Trash", isDirectory: true)
        let validator = RecordingTrashRootValidator(allowedURL: expectedRoot)
        let counter = RecordingTrashCounter(result: .success(0))
        let persistence = MemoryBookmarkPersistence()
        let codec = PathBookmarkCodec()
        let service = makeService(
            root: expectedRoot,
            validator: validator,
            counter: counter,
            persistence: persistence,
            codec: codec
        )

        await XCTAssertThrowsErrorAsync(try await service.saveSelection(wrongRoot)) { error in
            XCTAssertEqual(error as? TrashAccessError, .invalidRoot)
        }

        XCTAssertEqual(validator.validationCount, 1)
        XCTAssertEqual(counter.count, 0)
        XCTAssertEqual(codec.createCount, 0)
        XCTAssertEqual(persistence.saveCount, 0)
    }

    func testStaleBookmarkAndDeniedScopeAreNeverCounted() async throws {
        let root = selectedURL
        let persistence = MemoryBookmarkPersistence(value: Data(root.path.utf8))
        let codec = PathBookmarkCodec()
        codec.isStale = true
        let counter = RecordingTrashCounter(result: .success(0))
        let staleService = makeService(
            root: root,
            validator: RecordingTrashRootValidator(allowedURL: root),
            counter: counter,
            persistence: persistence,
            codec: codec
        )

        await XCTAssertThrowsErrorAsync(try await staleService.checkSavedAccess()) { error in
            XCTAssertEqual(error as? TrashAccessError, .staleBookmark)
        }
        XCTAssertEqual(counter.count, 0)

        codec.isStale = false
        let deniedScope = RecordingScopeAccess(startResult: false)
        let deniedService = makeService(
            root: root,
            validator: RecordingTrashRootValidator(allowedURL: root),
            counter: counter,
            persistence: persistence,
            codec: codec,
            scope: deniedScope
        )
        await XCTAssertThrowsErrorAsync(try await deniedService.checkSavedAccess()) { error in
            XCTAssertEqual(error as? TrashAccessError, .accessDenied)
        }
        XCTAssertEqual(counter.count, 0)
        XCTAssertEqual(deniedScope.startCount, 1)
        XCTAssertEqual(deniedScope.stopCount, 0)
    }

    func testFreshServiceRereadsPersistedGrantAndCountsOnlyImmediateChildren() async throws {
        let root = try makeTemporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        try Data("one".utf8).write(to: root.appendingPathComponent("one.txt"))
        let nested = root.appendingPathComponent("nested", isDirectory: true)
        try FileManager.default.createDirectory(at: nested, withIntermediateDirectories: false)
        try Data("ignored".utf8).write(to: nested.appendingPathComponent("inside.txt"))

        let persistence = MemoryBookmarkPersistence()
        let codec = PathBookmarkCodec()
        let validator = RecordingTrashRootValidator(allowedURL: root)
        let firstScope = RecordingScopeAccess()
        let firstService = makeService(
            root: root,
            validator: validator,
            counter: FoundationTrashItemCounter(),
            persistence: persistence,
            codec: codec,
            scope: firstScope
        )

        let selected = try await firstService.saveSelection(root)
        XCTAssertEqual(selected.itemCount, 2)

        let secondScope = RecordingScopeAccess()
        let freshService = makeService(
            root: root,
            validator: validator,
            counter: FoundationTrashItemCounter(),
            persistence: persistence,
            codec: codec,
            scope: secondScope
        )
        let restored = try await freshService.checkSavedAccess()

        XCTAssertEqual(restored, selected)
        XCTAssertEqual(firstScope.startCount, 1)
        XCTAssertEqual(firstScope.stopCount, 1)
        XCTAssertEqual(secondScope.startCount, 1)
        XCTAssertEqual(secondScope.stopCount, 1)
    }

    func testScopedAccessBalancesWhenReadThrows() async {
        let root = selectedURL
        let scope = RecordingScopeAccess()
        let service = makeService(
            root: root,
            validator: RecordingTrashRootValidator(allowedURL: root),
            counter: RecordingTrashCounter(result: .failure(TrashAccessTestFailure.denied)),
            persistence: MemoryBookmarkPersistence(),
            codec: PathBookmarkCodec(),
            scope: scope
        )

        await XCTAssertThrowsErrorAsync(try await service.saveSelection(root))

        XCTAssertEqual(scope.startCount, 1)
        XCTAssertEqual(scope.stopCount, 1)
    }

    func testPersistenceFailureIsNotReportedAsSuccessfulSelection() async {
        let root = selectedURL
        let persistence = MemoryBookmarkPersistence()
        persistence.saveError = TrashAccessTestFailure.denied
        let service = makeService(
            root: root,
            validator: RecordingTrashRootValidator(allowedURL: root),
            counter: RecordingTrashCounter(result: .success(4)),
            persistence: persistence,
            codec: PathBookmarkCodec()
        )

        await XCTAssertThrowsErrorAsync(try await service.saveSelection(root)) { error in
            XCTAssertEqual(error as? TrashAccessError, .persistenceFailure)
        }
    }

    func testForgetRemovesOnlyTrashBookmarkKey() throws {
        let suiteName = IsolatedDefaults.suiteName("TrashAccessTests")
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { IsolatedDefaults.remove(suiteName) }
        defaults.set(Data("trash".utf8), forKey: FoundationTrashAccessService.storageKey)
        defaults.set(Data("keep".utf8), forKey: "unrelated.bookmark")
        let persistence = UserDefaultsBookmarkRegistryPersistence(
            defaults: defaults,
            storageKey: FoundationTrashAccessService.storageKey
        )
        let service = makeService(
            root: selectedURL,
            validator: RecordingTrashRootValidator(allowedURL: selectedURL),
            counter: RecordingTrashCounter(result: .success(0)),
            persistence: persistence,
            codec: PathBookmarkCodec()
        )

        try service.forgetAccess()

        XCTAssertNil(defaults.data(forKey: FoundationTrashAccessService.storageKey))
        XCTAssertEqual(defaults.data(forKey: "unrelated.bookmark"), Data("keep".utf8))
    }

    private func makeModel(
        service: any TrashAccessServicing = FakeTrashAccessService(),
        picker: (any FolderSelectionProviding)? = nil,
        settings: (any TrashSettingsOpening)? = nil
    ) -> TrashAccessViewModel {
        TrashAccessViewModel(
            service: service,
            picker: picker ?? FakeTrashPicker(result: .cancelled),
            settingsOpener: settings ?? FakeTrashSettingsOpener(result: true)
        )
    }

    private func makeService(
        root: URL,
        validator: any TrashRootValidating,
        counter: any TrashItemCounting,
        persistence: any BookmarkRegistryPersisting,
        codec: any SecurityScopedBookmarkCoding,
        scope: any SecurityScopedResourceAccessing = RecordingScopeAccess()
    ) -> FoundationTrashAccessService {
        FoundationTrashAccessService(
            rootProvider: FixedTrashRootProvider(url: root),
            rootValidator: validator,
            counter: counter,
            persistence: persistence,
            codec: codec,
            resourceAccess: scope
        )
    }

    private func makeTemporaryDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("TrashAccessTests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
        return url
    }
}

private func XCTAssertThrowsErrorAsync<T>(
    _ expression: @autoclosure () async throws -> T,
    _ errorHandler: (Error) -> Void = { _ in },
    file: StaticString = #filePath,
    line: UInt = #line
) async {
    do {
        _ = try await expression()
        XCTFail("Expected expression to throw", file: file, line: line)
    } catch {
        errorHandler(error)
    }
}
