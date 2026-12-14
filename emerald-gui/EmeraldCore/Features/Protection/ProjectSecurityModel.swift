import AppKit
import Observation
@preconcurrency import EmeraldRustFFI

/// The app's only network client: OSV.dev, and only after the user agreed. Request bodies come
/// from the engine and hold each package's ecosystem, name and version; no cookies, cache or
/// credentials are kept and nothing identifies the user or the project.
struct OSVClient: Sendable {
    enum Failure: Error, Equatable {
        case offline
        case failed
    }

    static let liveBase = URL(string: "https://api.osv.dev/v1/")!
    let base: URL
    let session: URLSession

    static func makeSession(protocolClasses: [AnyClass]? = nil) -> URLSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCache = nil
        configuration.urlCredentialStorage = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.timeoutIntervalForRequest = 15
        configuration.timeoutIntervalForResource = 60
        configuration.waitsForConnectivity = false
        configuration.httpAdditionalHeaders = ["User-Agent": "EmeraldCore"]
        if let protocolClasses {
            configuration.protocolClasses = protocolClasses
        }
        return URLSession(configuration: configuration)
    }

    static func live(arguments: [String] = ProcessInfo.processInfo.arguments) -> OSVClient {
        #if DEBUG
        // A test process may point at a mock server on this Mac; nothing else can change the host.
        if let index = arguments.firstIndex(of: "-uiTestOSVBaseURL"), arguments.indices.contains(index + 1),
           let url = URL(string: arguments[index + 1]), ["127.0.0.1", "localhost"].contains(url.host ?? "") {
            return OSVClient(base: url, session: makeSession())
        }
        #endif
        return OSVClient(base: liveBase, session: makeSession())
    }

    func queryBatch(_ body: String) async throws -> String {
        var request = URLRequest(url: base.appendingPathComponent("querybatch"))
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = Data(body.utf8)
        return try await send(request)
    }

    /// `id` comes from an OSV.dev answer; anything but an advisory id shape is refused.
    func vulnerability(_ id: String) async throws -> String {
        guard id.range(of: #"^[A-Za-z0-9._:-]{1,64}$"#, options: .regularExpression) != nil else {
            throw Failure.failed
        }
        return try await send(URLRequest(url: base.appendingPathComponent("vulns").appendingPathComponent(id)))
    }

    private static let offlineCodes: Set<URLError.Code> = [
        .notConnectedToInternet, .networkConnectionLost, .cannotFindHost, .cannotConnectToHost,
        .dnsLookupFailed, .internationalRoamingOff, .dataNotAllowed,
    ]

    /// One retry, two seconds later, for a timeout, a 5xx or a 429.
    private func send(_ request: URLRequest) async throws -> String {
        for attempt in 0..<2 {
            do {
                let (data, response) = try await session.data(for: request)
                let status = (response as? HTTPURLResponse)?.statusCode ?? 0
                if status == 200, let text = String(data: data, encoding: .utf8) {
                    return text
                }
                if attempt == 0, status == 429 || (500...599).contains(status) {
                    try await Task.sleep(for: .seconds(2))
                    continue
                }
                throw Failure.failed
            } catch let error as URLError {
                if Self.offlineCodes.contains(error.code) { throw Failure.offline }
                if error.code == .cancelled { throw CancellationError() }
                if attempt == 0, error.code == .timedOut {
                    try await Task.sleep(for: .seconds(2))
                    continue
                }
                throw Failure.failed
            }
        }
        throw Failure.failed
    }
}

/// OSV.dev lookup of the locked versions the engine read. `querybatch` answers with advisory
/// ids; up to 200 of them are then fetched four at a time for severity and the fixed version.
enum DependencyCheck {
    static let maxDetails = 200
    static let concurrentDetails = 4
    static let maxPages = 3

    enum Outcome: Equatable {
        case checked(findings: [FfiSecurityFinding], packages: Int, partial: Bool)
        case offline
        case failed
    }

    static func run(packages: [FfiSecurityPackage], engine: any ProjectSecurityTaskService,
                    client: OSVClient) async -> Outcome {
        var matches: [FfiOsvMatch] = []
        var partial = false
        let batches = engine.osvBatches(packages)
        do {
            for batch in batches {
                var page: FfiOsvBatch? = batch
                var pages = 0
                while let current = page {
                    try Task.checkCancellation()
                    let response = try await client.queryBatch(current.body)
                    let result = try engine.osvParseBatch(current.queries, response: response)
                    matches += result.matches
                    pages += 1
                    page = result.next
                    if page != nil, pages >= maxPages {
                        partial = true
                        break
                    }
                }
            }
        } catch OSVClient.Failure.offline {
            return .offline
        } catch {
            return .failed
        }

        // shortcut: an id shared by two locked versions is read for the first one only (its
        // fixed version); upgrade when a lockfile repeats one advisory across versions.
        var firstQuery: [String: FfiOsvQuery] = [:]
        var order: [String] = []
        for match in matches {
            for id in match.ids where firstQuery[id] == nil {
                firstQuery[id] = match.query
                order.append(id)
            }
        }
        if order.count > maxDetails { partial = true }
        let wanted = Array(order.prefix(maxDetails))
        let advisories = await withTaskGroup(of: FfiOsvAdvisory?.self) { group in
            var remaining = wanted.makeIterator()
            var found: [FfiOsvAdvisory] = []
            func startNext() {
                guard let id = remaining.next(), let query = firstQuery[id] else { return }
                group.addTask {
                    guard let body = try? await client.vulnerability(id) else { return nil }
                    return try? engine.osvParseVulnerability(body, query: query)
                }
            }
            for _ in 0..<concurrentDetails { startNext() }
            while let advisory = await group.next() {
                if let advisory { found.append(advisory) }
                startNext()
            }
            return found
        }
        let findings = engine.dependencyFindings(packages, matches: matches, advisories: advisories)
        let queried = Set(batches.flatMap(\.queries).map { "\($0.ecosystem)\u{0}\($0.name)\u{0}\($0.version)" }).count
        return .checked(findings: findings, packages: queried, partial: partial)
    }
}

/// Consent to the OSV.dev lookup, set from the first-use sheet or Settings.
enum OSVConsent: String {
    case granted
    case declined

    static let storageKey = "appStore.projectSecurity.osvConsent.v1"
}

@MainActor
@Observable
final class ProjectSecurityViewModel {
    enum Phase: Equatable {
        case idle
        case scanning
        case loaded
        case failed
    }

    enum DependencyState: Equatable {
        /// No supported lockfile listed a public package.
        case none
        case askConsent
        case declined
        case checking
        case checked(packages: Int, vulnerable: Int, partial: Bool)
        case offline
        case failed
    }

    enum Filter: String, Hashable, CaseIterable {
        case all, secret, dependency, pattern
    }

    struct Engine: Sendable {
        var scan: @Sendable (_ grantID: String, _ progress: FfiProgressCallback, _ cancel: CancellationToken) async throws -> FfiSecurityReport
        var checkDependencies: @Sendable (_ packages: [FfiSecurityPackage]) async -> DependencyCheck.Outcome
        var withFile: @Sendable (_ grantID: String, _ path: String, _ body: @escaping @Sendable (URL) async -> Void) async -> Void

        static func live(service: LiveSelectedProjectSecurityAccessService = LiveSelectedProjectSecurityAccessService(),
                         tasks: any ProjectSecurityTaskService = EmeraldBridge.shared,
                         client: OSVClient = .live()) -> Engine {
            Engine(
                scan: { try await service.scan(grantID: $0, callback: $1, cancelToken: $2) },
                checkDependencies: { await DependencyCheck.run(packages: $0, engine: tasks, client: client) },
                withFile: { grantID, path, body in _ = try? await service.withFile(grantID: grantID, path: path, body) })
        }
    }

    private(set) var phase: Phase = .idle
    private(set) var report: FfiSecurityReport?
    private(set) var dependencyFindings: [FfiSecurityFinding] = []
    private(set) var dependencyState: DependencyState = .none
    private(set) var scannedGrantID: String?
    private(set) var progressPhase = ""
    private(set) var progressCurrent: UInt64 = 0
    private(set) var progressTotal: UInt64 = 0
    var filter: Filter = .all
    var selectedID: String?
    var showsIgnored = false
    /// The test-code group starts folded.
    var showsTestCode = false
    private(set) var ignored: Set<String>

    private let engine: Engine
    private let defaults: UserDefaults
    private var scanTask: Task<Void, Never>?
    private var dependencyTask: Task<Void, Never>?
    private var cancelToken: CancellationToken?
    private var generation = 0
    static let ignoredKey = "appStore.projectSecurity.ignored.v1"

    init(engine: Engine = .live(), defaults: UserDefaults = TestProcessIsolation.appStorage) {
        self.engine = engine
        self.defaults = defaults
        ignored = Set(defaults.stringArray(forKey: Self.ignoredKey) ?? [])
    }

    var isBusy: Bool { phase == .scanning || dependencyState == .checking }

    var consent: OSVConsent? {
        defaults.string(forKey: OSVConsent.storageKey).flatMap(OSVConsent.init(rawValue:))
    }

    /// Every finding of the last scan with dependency results, most severe first.
    var allFindings: [FfiSecurityFinding] {
        let local = report?.findings ?? []
        return (local + dependencyFindings).sorted { lhs, rhs in
            (lhs.severity.rank, lhs.path, lhs.line) < (rhs.severity.rank, rhs.path, rhs.line)
        }
    }

    private func isListed(_ finding: FfiSecurityFinding) -> Bool {
        (showsIgnored || !ignored.contains(finding.fingerprint)) && filter.matches(finding.category)
    }

    /// The main list: everything outside tests and test data.
    var visibleFindings: [FfiSecurityFinding] {
        allFindings.filter { !$0.testCode && isListed($0) }
    }

    /// The test-code group's rows, shown only while it is open.
    var testCodeFindings: [FfiSecurityFinding] {
        allFindings.filter { $0.testCode && isListed($0) }
    }

    var testCodeCount: Int {
        allFindings.filter { $0.testCode && !ignored.contains($0.fingerprint) }.count
    }

    var ignoredCount: Int {
        allFindings.filter { ignored.contains($0.fingerprint) }.count
    }

    /// What the conclusion counts: outside test code and not ignored.
    var activeFindings: [FfiSecurityFinding] {
        allFindings.filter { !$0.testCode && !ignored.contains($0.fingerprint) }
    }

    /// Danger for a high item, attention for a medium one, neutral for low or review only, calm for none.
    var conclusionTone: ResultTone {
        switch activeFindings.map(\.severity.rank).min() {
        case nil: .calm
        case FfiSecuritySeverity.high.rank: .danger
        case FfiSecuritySeverity.medium.rank: .attention
        default: .neutral
        }
    }

    /// What a filter chip counts: the rows the main list shows under it ("Show ignored" included).
    func count(_ filter: Filter) -> Int {
        allFindings.filter {
            !$0.testCode && (showsIgnored || !ignored.contains($0.fingerprint)) && filter.matches($0.category)
        }.count
    }

    /// Severity counts leave test code out; it has its own chip.
    func count(_ severity: FfiSecuritySeverity) -> Int {
        allFindings.filter { $0.severity == severity && !$0.testCode && !ignored.contains($0.fingerprint) }.count
    }

    var selected: FfiSecurityFinding? {
        (visibleFindings + (showsTestCode ? testCodeFindings : [])).first { $0.fingerprint == selectedID }
    }

    func scan(grantID: String) {
        stop()
        generation += 1
        let current = generation
        let token = CancellationToken()
        cancelToken = token
        scannedGrantID = grantID
        report = nil
        dependencyFindings = []
        dependencyState = .none
        selectedID = nil
        progressPhase = "listing"
        progressCurrent = 0
        progressTotal = 0
        phase = .scanning
        let (stream, tracker) = ProgressTracker.makeStream()
        Task { [weak self] in
            for await info in stream {
                guard let self, current == self.generation else { return }
                self.progressPhase = info.message
                self.progressCurrent = info.current
                self.progressTotal = info.total
            }
        }
        scanTask = Task { [engine] in
            let outcome = try? await engine.scan(grantID, tracker, token)
            tracker.finish()
            // A newer scan or a stop already replaced this one.
            guard current == generation else { return }
            guard let outcome, !outcome.cancelled else {
                phase = outcome == nil ? .failed : .idle
                return
            }
            report = outcome
            phase = .loaded
            selectedID = visibleFindings.first?.fingerprint
            startDependencyCheck()
        }
    }

    func stop() {
        generation += 1
        cancelToken?.cancel()
        scanTask?.cancel()
        dependencyTask?.cancel()
        if phase == .scanning { phase = .idle }
        if dependencyState == .checking { dependencyState = .none }
    }

    /// "New Scan": back to the start screen; the folder and filters stay.
    func returnToSetup() {
        stop()
        phase = .idle
    }

    /// Decides what happens to the locked versions: nothing without public packages, the
    /// consent sheet when never asked, nothing when declined, the lookup when agreed.
    func startDependencyCheck() {
        guard let packages = report?.packages, !packages.isEmpty else {
            dependencyState = .none
            return
        }
        switch consent {
        case nil:
            dependencyState = .askConsent
        case .declined:
            dependencyState = .declined
        case .granted:
            dependencyState = .checking
            let current = generation
            dependencyTask = Task { [engine] in
                let outcome = await engine.checkDependencies(packages)
                guard current == generation, !Task.isCancelled else { return }
                switch outcome {
                case .checked(let findings, let count, let partial):
                    dependencyFindings = findings
                    dependencyState = .checked(packages: count, vulnerable: findings.count, partial: partial)
                case .offline:
                    dependencyState = .offline
                case .failed:
                    dependencyState = .failed
                }
                if selectedID == nil { selectedID = visibleFindings.first?.fingerprint }
            }
        }
    }

    /// The sheet's answer. Either way the other two checks' results stay as they are.
    func answerConsent(send: Bool) {
        defaults.set((send ? OSVConsent.granted : .declined).rawValue, forKey: OSVConsent.storageKey)
        startDependencyCheck()
    }

    /// "Allow…" after declining shows the same sheet again.
    func askConsentAgain() {
        dependencyState = .askConsent
    }

    func toggleIgnored(_ finding: FfiSecurityFinding) {
        if ignored.contains(finding.fingerprint) {
            ignored.remove(finding.fingerprint)
        } else {
            ignored.insert(finding.fingerprint)
            if !showsIgnored, selectedID == finding.fingerprint {
                selectedID = visibleFindings.first?.fingerprint
            }
        }
        defaults.set(ignored.sorted(), forKey: Self.ignoredKey)
    }

    /// Finder and the editor get the file while the folder's scope is still open.
    func reveal(_ finding: FfiSecurityFinding) async {
        guard let grantID = scannedGrantID else { return }
        await engine.withFile(grantID, finding.path) { url in
            await MainActor.run { NSWorkspace.shared.activateFileViewerSelecting([url]) }
        }
    }

    func open(_ finding: FfiSecurityFinding) async {
        guard let grantID = scannedGrantID, finding.canOpenInEditor else { return }
        await engine.withFile(grantID, finding.path) { url in
            await MainActor.run { _ = NSWorkspace.shared.open(url) }
        }
    }
}

extension ProjectSecurityViewModel.Filter {
    func matches(_ category: FfiSecurityCategory) -> Bool {
        switch self {
        case .all: return true
        case .secret: return category == .secret
        case .dependency: return category == .dependency
        case .pattern: return category == .pattern
        }
    }
}

extension FfiSecurityFinding {
    /// A certificate bundle found by its name is binary: Finder only.
    var canOpenInEditor: Bool { !(category == .secret && line == 0) }
}

extension FfiSecuritySeverity {
    var rank: Int {
        switch self {
        case .high: return 0
        case .medium: return 1
        case .low: return 2
        case .needsReview: return 3
        }
    }
}
