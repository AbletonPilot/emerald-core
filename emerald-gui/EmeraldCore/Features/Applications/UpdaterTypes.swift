import SwiftUI
import EmeraldRustFFI

/// Validates the exact reviewed-ID set before any UI trusts provider results.
/// A malformed batch is normalized to one refresh-required failure per
/// reviewed ID so no reviewed row can remain pending or appear successful.
struct UpdateBatchTruth {
    let batch: FfiBatchUpdateResult
    let isExact: Bool

    static func normalize(
        reviewedIds: [String],
        result: FfiBatchUpdateResult
    ) -> UpdateBatchTruth {
        let reviewedSet = Set(reviewedIds)
        let resultIds = result.results.map(\.updateId)
        let exact = reviewedSet.count == reviewedIds.count
            && resultIds.count == reviewedIds.count
            && Set(resultIds) == reviewedSet

        let normalizedResults: [FfiAppUpdateResult]
        if exact {
            let resultsById = Dictionary(uniqueKeysWithValues: result.results.map { ($0.updateId, $0) })
            normalizedResults = reviewedIds.compactMap { resultsById[$0] }
        } else {
            let refreshRequired = String(localized: "updater.refreshRequired")
            normalizedResults = reviewedIds.map { updateId in
                FfiAppUpdateResult(
                    updateId: updateId,
                    name: "",
                    updateSource: "",
                    terminal: .failed,
                    reason: .invalidProviderAuthority,
                    outcome: refreshRequired
                )
            }
        }

        let succeeded = normalizedResults.filter { $0.terminal == .success }.count
        let failed = normalizedResults.filter { $0.terminal == .failed }.count
        let skipped = normalizedResults.count - succeeded - failed
        return UpdateBatchTruth(
            batch: FfiBatchUpdateResult(
                results: normalizedResults,
                succeeded: UInt64(succeeded),
                failed: UInt64(failed),
                skipped: UInt64(skipped),
                durationMs: result.durationMs
            ),
            isExact: exact
        )
    }
}

// MARK: - Flow State

extension UpdaterView {
    enum FlowState: Equatable {
        case idle, scanning, loaded, error
    }
}

// MARK: - Update Row State

extension UpdaterView {
    enum UpdateRowState: Equatable {
        case idle
        case updating
        case succeeded
        case skipped(String)
        case failed(String)
    }

    struct BatchReconciliation {
        let batch: FfiBatchUpdateResult
        let statesById: [String: UpdateRowState]
        let isExact: Bool
    }

    static func reconcileBatch(
        reviewedIds: [String],
        result: FfiBatchUpdateResult
    ) -> BatchReconciliation {
        let truth = UpdateBatchTruth.normalize(reviewedIds: reviewedIds, result: result)
        let states = truth.batch.results.reduce(into: [String: UpdateRowState]()) { states, item in
            switch item.terminal {
            case .success:
                states[item.updateId] = .succeeded
            case .skipped:
                states[item.updateId] = .skipped(item.outcome)
            case .failed:
                states[item.updateId] = .failed(item.outcome)
            }
        }
        return BatchReconciliation(batch: truth.batch, statesById: states, isExact: truth.isExact)
    }
}

// MARK: - Source Filter

extension UpdaterView {
    enum SourceFilter: String, CaseIterable, Identifiable {
        case all = "All"
        case homebrew = "Homebrew"
        case macAppStore = "App Store"
        case sparkle = "Sparkle"

        var id: String { rawValue }
        var label: String { rawValue }

        /// Localized filter label. Only `.all` is translated — the others are
        /// product names (Homebrew, App Store, Sparkle) kept verbatim.
        var displayName: String {
            switch self {
            case .all: return String(localized: "updater.filter.all")
            default:   return rawValue
            }
        }

        var icon: String {
            switch self {
            case .all: return "square.grid.2x2"
            case .homebrew: return "mug.fill"
            case .macAppStore: return "bag.fill"
            case .sparkle: return "sparkles"
            }
        }

        func matches(_ source: String) -> Bool {
            switch self {
            case .all: return true
            case .homebrew: return source == "Homebrew Cask"
            case .macAppStore: return source == "Mac App Store"
            case .sparkle: return source == "Sparkle (In-App)"
            }
        }
    }
}
