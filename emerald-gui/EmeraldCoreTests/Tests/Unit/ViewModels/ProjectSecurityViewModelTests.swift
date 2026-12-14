import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Project Security state, consent and the OSV.dev client. Nothing here reaches a real folder or
/// the network: the engine is a fake and URLSession answers from `StubOSV` inside the process.
@MainActor
final class ProjectSecurityViewModelTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() {
        super.setUp()
        suite = "com.emeraldcore.app.tests.projectSecurity.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        StubOSV.reset()
        super.tearDown()
    }

    private func finding(_ rule: String, _ severity: FfiSecuritySeverity = .high,
                         category: FfiSecurityCategory = .pattern, testCode: Bool = false) -> FfiSecurityFinding {
        FfiSecurityFinding(category: category, severity: severity, ruleId: rule, path: "a/\(rule)", line: 3,
                           evidence: "x", maskedValue: "", git: .tracked, falsePositive: testCode ? .high : .low,
                           fingerprint: "fp-\(rule)", dependency: nil, testCode: testCode)
    }

    private func report(packages: Int = 1) -> FfiSecurityReport {
        FfiSecurityReport(
            findings: [finding("pipe-to-shell", .medium), finding("github-pat", category: .secret)],
            packages: (0..<packages).map {
                FfiSecurityPackage(ecosystem: "npm", name: "p\($0)", version: "1.0.0", path: "package-lock.json", line: 1)
            },
            lockfiles: [], scannedFiles: 10, skippedFiles: 0, skippedFolders: 0, truncated: false, cancelled: false)
    }

    private final class Calls: @unchecked Sendable {
        var lookups = 0
    }

    private func model(report: FfiSecurityReport, outcome: DependencyCheck.Outcome = .checked(findings: [], packages: 1, partial: false),
                       calls: Calls = Calls()) -> ProjectSecurityViewModel {
        let engine = ProjectSecurityViewModel.Engine(
            scan: { _, _, _ in report },
            checkDependencies: { _ in calls.lookups += 1; return outcome },
            withFile: { _, _, _ in })
        return ProjectSecurityViewModel(engine: engine, defaults: defaults)
    }

    private func settle(_ model: ProjectSecurityViewModel, until done: @escaping () -> Bool) async {
        for _ in 0..<200 where !done() {
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    func testFirstScanAsksBeforeSendingAndKeepsLocalResults() async {
        let calls = Calls()
        let model = model(report: report(), calls: calls)
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        XCTAssertEqual(model.dependencyState, .askConsent)
        XCTAssertEqual(model.allFindings.map(\.ruleId), ["github-pat", "pipe-to-shell"], "most severe first")
        XCTAssertEqual(calls.lookups, 0, "nothing is sent before the answer")
    }

    func testDontSendIsRememberedAndNeverLooksUp() async {
        let calls = Calls()
        let model = model(report: report(), calls: calls)
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        model.answerConsent(send: false)
        XCTAssertEqual(defaults.string(forKey: OSVConsent.storageKey), "declined")
        XCTAssertEqual(model.dependencyState, .declined)
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        XCTAssertEqual(model.dependencyState, .declined, "no second sheet after declining")
        XCTAssertEqual(calls.lookups, 0)
        XCTAssertEqual(model.allFindings.count, 2)
    }

    func testSendRunsTheLookupAndMergesDependencyFindings() async {
        let dependency = finding("GHSA-x", .high, category: .dependency)
        let model = model(report: report(), outcome: .checked(findings: [dependency], packages: 1, partial: false))
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        model.answerConsent(send: true)
        await settle(model) { model.dependencyState != .checking }
        XCTAssertEqual(model.dependencyState, .checked(packages: 1, vulnerable: 1, partial: false))
        XCTAssertEqual(model.count(.high), 2)
        model.filter = .dependency
        XCTAssertEqual(model.visibleFindings.map(\.ruleId), ["GHSA-x"])
    }

    func testOfflineIsAStateNotAFailure() async {
        defaults.set(OSVConsent.granted.rawValue, forKey: OSVConsent.storageKey)
        let model = model(report: report(), outcome: .offline)
        model.scan(grantID: "g")
        await settle(model) { model.dependencyState == .offline }
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertEqual(model.dependencyState, .offline)
        XCTAssertEqual(model.allFindings.count, 2)
    }

    func testNoLockedPackagesNeedNoConsent() async {
        let model = model(report: report(packages: 0))
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        XCTAssertEqual(model.dependencyState, .none)
    }

    func testIgnoreIsStoredInAppDataAndCanBeUndone() async {
        let model = model(report: report(packages: 0))
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        let target = model.allFindings[0]
        model.toggleIgnored(target)
        XCTAssertEqual(defaults.stringArray(forKey: ProjectSecurityViewModel.ignoredKey), [target.fingerprint])
        XCTAssertFalse(model.visibleFindings.contains(target))
        XCTAssertEqual(model.ignoredCount, 1)
        model.showsIgnored = true
        XCTAssertTrue(model.visibleFindings.contains(target))
        model.toggleIgnored(target)
        XCTAssertEqual(defaults.stringArray(forKey: ProjectSecurityViewModel.ignoredKey), [])
        XCTAssertEqual(model.ignoredCount, 0)
    }

    /// A chip counts the rows its list shows: an ignored finding counts once "Show ignored" is on.
    func testAChipCountsTheRowsItsListShows() async {
        let model = model(report: report(packages: 0))
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        let all = model.visibleFindings.count
        model.toggleIgnored(model.allFindings[0])
        XCTAssertEqual(model.count(ProjectSecurityViewModel.Filter.all), all - 1)
        model.showsIgnored = true
        XCTAssertEqual(model.count(ProjectSecurityViewModel.Filter.all), all)
        XCTAssertEqual(model.count(ProjectSecurityViewModel.Filter.all), model.visibleFindings.count)
    }

    /// Test code is its own folded group: out of the severity counts, counted on its own chip,
    /// listed only when opened, and still ignorable.
    func testTestCodeIsAFoldedGroupOutsideTheCounts() async {
        let report = FfiSecurityReport(
            findings: [finding("github-pat", category: .secret), finding("generic-api-key", .needsReview, category: .secret, testCode: true),
                       finding("js-tls-verification-disabled", .low, testCode: true)],
            packages: [], lockfiles: [], scannedFiles: 3, skippedFiles: 0, skippedFolders: 0, truncated: false, cancelled: false)
        let model = model(report: report)
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        XCTAssertEqual([model.count(.high), model.count(.medium), model.count(.low), model.count(.needsReview)], [1, 0, 0, 0])
        XCTAssertEqual(model.testCodeCount, 2)
        XCTAssertFalse(model.showsTestCode, "folded at first")
        XCTAssertEqual(model.visibleFindings.map(\.ruleId), ["github-pat"])
        XCTAssertEqual(model.testCodeFindings.map(\.ruleId), ["js-tls-verification-disabled", "generic-api-key"])
        model.filter = .pattern
        XCTAssertEqual(model.testCodeFindings.map(\.ruleId), ["js-tls-verification-disabled"])
        model.filter = .all
        model.toggleIgnored(model.testCodeFindings[0])
        XCTAssertEqual(model.testCodeCount, 1)
        XCTAssertEqual(model.ignoredCount, 1)
        XCTAssertEqual(model.testCodeFindings.map(\.ruleId), ["generic-api-key"])
    }

    /// The conclusion ("Items to check: N") and its colour count only findings outside test code
    /// and not ignored: a high finding in a test fixture never turns the result red.
    func testTheConclusionLeavesOutTestCodeAndIgnoredFindings() async throws {
        let report = FfiSecurityReport(
            findings: [finding("pipe-to-shell", .low), finding("github-pat", .high, category: .secret, testCode: true),
                       finding("aws-key", .high, category: .secret, testCode: true), finding("curl-insecure", .medium)],
            packages: [], lockfiles: [], scannedFiles: 4, skippedFiles: 0, skippedFolders: 0, truncated: false, cancelled: false)
        let model = model(report: report)
        model.scan(grantID: "g")
        await settle(model) { model.phase == .loaded }
        XCTAssertEqual(model.activeFindings.map(\.ruleId).sorted(), ["curl-insecure", "pipe-to-shell"])
        XCTAssertEqual(model.conclusionTone, .attention, "the test-code highs do not count")
        model.toggleIgnored(try XCTUnwrap(model.visibleFindings.first { $0.ruleId == "curl-insecure" }))
        XCTAssertEqual(model.activeFindings.map(\.ruleId), ["pipe-to-shell"])
        XCTAssertEqual(model.conclusionTone, .neutral)
        model.toggleIgnored(try XCTUnwrap(model.visibleFindings.first { $0.ruleId == "pipe-to-shell" }))
        XCTAssertTrue(model.activeFindings.isEmpty)
        XCTAssertEqual(model.conclusionTone, .calm, "only test code left: nothing to check")
    }

    func testStopDropsALateResult() async {
        let engine = ProjectSecurityViewModel.Engine(
            scan: { _, _, _ in
                try await Task.sleep(for: .milliseconds(150))
                return FfiSecurityReport(findings: [], packages: [], lockfiles: [], scannedFiles: 1, skippedFiles: 0,
                                         skippedFolders: 0, truncated: false, cancelled: false)
            },
            checkDependencies: { _ in .failed },
            withFile: { _, _, _ in })
        let model = ProjectSecurityViewModel(engine: engine, defaults: defaults)
        model.scan(grantID: "g")
        XCTAssertEqual(model.phase, .scanning)
        model.stop()
        XCTAssertEqual(model.phase, .idle)
        try? await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(model.phase, .idle)
        XCTAssertNil(model.report)
    }

    /// Every rule and state the screen can show has a sentence in all seven languages.
    func testEveryProjectSecuritySentenceIsTranslated() throws {
        let rules = ["install-script-remote-exec", "pipe-to-shell", "obfuscated-exec", "js-tls-verification-disabled",
                     "tls-verification-disabled", "insecure-registry", "extra-index-url", "unpinned-git-dependency",
                     "actions-pr-target-checkout", "actions-script-injection", "actions-unpinned-action",
                     "actions-write-all", "js-dynamic-exec", "python-shell-exec", "python-unsafe-deserialization",
                     "env-file-tracked"]
        var keys = rules.flatMap { rule in ["problem", "reason", "fix"].map { "projectSecurity.rule.\(rule).\($0)" } }
        keys += ["projectSecurity.title", "projectSecurity.consent.body", "projectSecurity.consent.dontSend",
                 "projectSecurity.deps.offline", "projectSecurity.deps.asking", "projectSecurity.secret.problem", "projectSecurity.dependency.fix",
                 "settings.osv.title", "sidebar.item.projectSecurity", "projectSecurity.testCode",
                 "projectSecurity.testCode.group", "projectSecurity.testCode.detail"]
        let bundle = Bundle(for: AppState.self)
        for language in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let path = try XCTUnwrap(bundle.path(forResource: language, ofType: "lproj"), language)
            let localized = try XCTUnwrap(Bundle(path: path))
            for key in keys {
                let value = localized.localizedString(forKey: key, value: "∅", table: nil)
                XCTAssertNotEqual(value, "∅", "\(language) misses \(key)")
            }
        }
    }

    // MARK: - OSV.dev client

    private func stubClient() -> OSVClient {
        OSVClient(base: URL(string: "https://osv.test/v1/")!, session: OSVClient.makeSession(protocolClasses: [StubOSV.self]))
    }

    func testQueryBatchSendsTheEngineBodyOnlyToQuerybatch() async throws {
        StubOSV.answer { _ in (200, #"{"results":[]}"#) }
        let body = #"{"queries":[{"package":{"ecosystem":"npm","name":"lodash"},"version":"4.17.20"}]}"#
        _ = try await stubClient().queryBatch(body)
        let request = try XCTUnwrap(StubOSV.requests.first)
        XCTAssertEqual(StubOSV.requests.count, 1)
        XCTAssertEqual(request.url?.absoluteString, "https://osv.test/v1/querybatch")
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(StubOSV.bodies.first, body)
        XCTAssertEqual(request.value(forHTTPHeaderField: "User-Agent"), "EmeraldCore")
        XCTAssertNil(request.value(forHTTPHeaderField: "Cookie"))
    }

    func testNoConnectionIsOffline() async {
        StubOSV.fail(URLError(.notConnectedToInternet))
        do {
            _ = try await stubClient().queryBatch("{}")
            XCTFail("expected offline")
        } catch {
            XCTAssertEqual(error as? OSVClient.Failure, .offline)
        }
    }

    func testServerErrorIsRetriedOnce() async throws {
        StubOSV.answer { attempt in attempt == 0 ? (503, "") : (200, "ok") }
        let answer = try await stubClient().queryBatch("{}")
        XCTAssertEqual(answer, "ok")
        XCTAssertEqual(StubOSV.requests.count, 2)
    }

    func testOnlyAdvisoryIdShapesAreFetched() async {
        StubOSV.answer { _ in (200, "{}") }
        do {
            _ = try await stubClient().vulnerability("../../etc")
            XCTFail("expected refusal")
        } catch {
            XCTAssertEqual(error as? OSVClient.Failure, .failed)
        }
        XCTAssertTrue(StubOSV.requests.isEmpty)
    }

    /// The real engine builds and reads the bodies; the stub answers 250 advisory ids, of which
    /// only 200 details are fetched, and no other URL is ever requested.
    func testLookupFetchesAtMostTwoHundredDetailsAndNothingElse() async {
        let ids = (0..<250).map { "GHSA-test-\($0)" }
        StubOSV.answer(by: { request, _ in
            if request.url?.lastPathComponent == "querybatch" {
                let vulns = ids.map { #"{"id":"\#($0)","modified":"x"}"# }.joined(separator: ",")
                return (200, #"{"results":[{"vulns":[\#(vulns)]}]}"#)
            }
            let id = request.url?.lastPathComponent ?? ""
            return (200, #"{"id":"\#(id)","database_specific":{"severity":"MODERATE"},"affected":[]}"#)
        })
        let package = FfiSecurityPackage(ecosystem: "npm", name: "lodash", version: "4.17.20",
                                         path: "package-lock.json", line: 7)
        let outcome = await DependencyCheck.run(packages: [package], engine: EmeraldBridge(engine: EmeraldEngine()),
                                                client: stubClient())
        guard case .checked(let findings, let packages, let partial) = outcome else {
            return XCTFail("\(outcome)")
        }
        XCTAssertEqual(packages, 1)
        XCTAssertTrue(partial)
        XCTAssertEqual(findings.count, 1)
        XCTAssertEqual(findings.first?.severity, .medium)
        let paths = StubOSV.requests.compactMap { $0.url?.path }
        XCTAssertEqual(paths.filter { $0 == "/v1/querybatch" }.count, 1)
        XCTAssertEqual(paths.filter { $0.hasPrefix("/v1/vulns/GHSA-test-") }.count, 200)
        XCTAssertEqual(paths.count, 201)
        XCTAssertFalse(StubOSV.bodies.joined().contains("package-lock"), "no path is sent")
    }
}

/// In-process URL loading for the OSV.dev client tests: no socket is opened.
final class StubOSV: URLProtocol, @unchecked Sendable {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var responder: ((URLRequest, Int) -> (Int, String))?
    nonisolated(unsafe) private static var failure: URLError?
    nonisolated(unsafe) private static var recorded: [URLRequest] = []
    nonisolated(unsafe) private static var recordedBodies: [String] = []

    static var requests: [URLRequest] { lock.withLock { recorded } }
    static var bodies: [String] { lock.withLock { recordedBodies } }

    static func answer(_ respond: @escaping (Int) -> (Int, String)) {
        answer(by: { _, attempt in respond(attempt) })
    }

    static func answer(by respond: @escaping (URLRequest, Int) -> (Int, String)) {
        lock.withLock { responder = respond; failure = nil }
    }

    static func fail(_ error: URLError) {
        lock.withLock { failure = error; responder = nil }
    }

    static func reset() {
        lock.withLock { responder = nil; failure = nil; recorded = []; recordedBodies = [] }
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        var body = ""
        if let stream = request.httpBodyStream {
            stream.open()
            var data = Data()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while stream.hasBytesAvailable {
                let read = stream.read(&buffer, maxLength: buffer.count)
                if read <= 0 { break }
                data.append(buffer, count: read)
            }
            stream.close()
            body = String(decoding: data, as: UTF8.self)
        } else if let data = request.httpBody {
            body = String(decoding: data, as: UTF8.self)
        }
        let (attempt, respond, error) = Self.lock.withLock { () -> (Int, ((URLRequest, Int) -> (Int, String))?, URLError?) in
            Self.recorded.append(request)
            Self.recordedBodies.append(body)
            return (Self.recorded.count - 1, Self.responder, Self.failure)
        }
        if let error {
            client?.urlProtocol(self, didFailWithError: error)
            return
        }
        let (status, text) = respond?(request, attempt) ?? (404, "")
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(text.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}
}
