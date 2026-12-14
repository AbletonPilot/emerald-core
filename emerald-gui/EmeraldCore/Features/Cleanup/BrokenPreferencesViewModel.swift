import Foundation
@preconcurrency import EmeraldRustFFI

/// Observations never become a cleanup selection or a confirmation request.
@MainActor
final class BrokenPreferencesViewModel: ObservableObject {
    enum FlowState: Equatable {
        case idle, scanning, review, cancelled, permissionRequired, stale, failed
    }
    @Published private(set) var flowState: FlowState = .idle
    @Published private(set) var review: FfiSelectedPreferencesReview?
    private(set) var reviewGrantID: String?
    private let access: any SelectedPreferencesAccessService
    private var generation: UInt64 = 0
    private var cancellation: CancellationToken?

    #if DEBUG
    private(set) var accessibilityFixtureMode: String?
    #endif

    init(access: any SelectedPreferencesAccessService = LiveSelectedPreferencesAccessService()) {
        self.access = access
    }

    var suspectedCount: Int { review?.items.filter { $0.validation == .malformed }.count ?? 0 }
    var validCount: Int { review?.items.filter { $0.validation == .validXml || $0.validation == .validBinary }.count ?? 0 }

    func startScan(grantID: String) async {
        invalidate()
        let request = generation
        let token = CancellationToken()
        cancellation = token
        reviewGrantID = grantID
        flowState = .scanning
        do {
            let result = try await access.scan(grantID: grantID, cancelToken: token)
            guard generation == request, reviewGrantID == grantID, cancellation === token else { return }
            guard !result.reviewId.isEmpty,
                  Set(result.items.map(\.candidateId)).count == result.items.count,
                  result.items.allSatisfy({ !$0.candidateId.isEmpty }) else {
                invalidate(state: .failed)
                return
            }
            cancellation = nil
            review = result
            flowState = result.terminal == .cancelled ? .cancelled : .review
        } catch {
            guard generation == request, cancellation === token else { return }
            presentFailure(error)
        }
    }

    func cancelScan() { invalidate(state: .cancelled) }
    func restartFlow() { invalidate() }
    func contextChanged() { invalidate(state: .stale) }
    func permissionFailed() { invalidate(state: .permissionRequired) }

    /// Returning checks the existing Rust snapshot, never reselecting a root.
    func validateReview() async {
        guard let review, let grantID = reviewGrantID, flowState != .scanning else { return }
        let request = generation
        do {
            let valid = try await access.validate(grantID: grantID, reviewID: review.reviewId)
            guard generation == request, self.review?.reviewId == review.reviewId else { return }
            if !valid { invalidate(state: .stale) }
        } catch {
            guard generation == request, self.review?.reviewId == review.reviewId else { return }
            presentFailure(error)
        }
    }

    private func presentFailure(_ error: any Error) {
        if error is CancellationError { invalidate(state: .cancelled); return }
        let accessError = error as? FileAccessError ?? FileAccessError.selectedRootError(error)
        if accessError == .identityChanged { invalidate(state: .stale) }
        else if accessError != nil { invalidate(state: .permissionRequired) }
        else { invalidate(state: .failed) }
    }

    private func invalidate(state: FlowState = .idle) {
        generation &+= 1
        cancellation?.cancel()
        cancellation = nil
        review = nil
        reviewGrantID = nil
        flowState = state
    }
}

extension BrokenPreferencesViewModel {
    static func makeDefault(arguments: [String] = ProcessInfo.processInfo.arguments) -> BrokenPreferencesViewModel {
        #if DEBUG
        let flag = "-uiTestPreferencesReadOnlyState"
        if arguments.filter({ $0 == flag }).count == 1,
           let index = arguments.firstIndex(of: flag), index + 1 < arguments.count,
           ["empty", "denied", "failed"].contains(arguments[index + 1]) {
            let mode = arguments[index + 1]
            let model = BrokenPreferencesViewModel(access: PreferencesAccessibilityFixture(mode: mode))
            model.accessibilityFixtureMode = mode
            return model
        }
        #endif
        return BrokenPreferencesViewModel()
    }
}

#if DEBUG
/// In-memory native accessibility verification only; no filesystem or authority calls.
private struct PreferencesAccessibilityFixture: SelectedPreferencesAccessService {
    let mode: String
    private struct SimulatedFailure: Error {}

    func scan(grantID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview {
        if mode == "denied" { throw FileAccessError.denied }
        if mode == "failed" { throw SimulatedFailure() }
        return .init(reviewId: "preferences-accessibility-fixture", rootLabel: "Synthetic Preferences",
                     terminal: .completed, examinedEntries: 0, skippedEntries: 0, items: [], issues: [])
    }

    func validate(grantID: String, reviewID: String) async throws -> Bool {
        reviewID == "preferences-accessibility-fixture"
    }
}
#endif
