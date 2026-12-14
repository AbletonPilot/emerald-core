import SwiftUI
import EmeraldRustFFI

struct StorageCoveragePresentation: Equatable {
    let terminal: FfiScanTerminal
    let issueReasons: [FfiScanIssueReason]
    let reviewedEntries: UInt64
    let unavailableEntries: UInt64
    let skippedEntries: UInt64
    /// Folders macOS guards with a consent prompt, not opened by design: said on their own
    /// line, never as a gap in coverage.
    let consentGuardedEntries: UInt64

    init(coverage: FfiStorageCoverage) {
        terminal = coverage.terminal
        issueReasons = coverage.issueReasons
        reviewedEntries = coverage.reviewedEntries
        unavailableEntries = coverage.unavailableEntries
        skippedEntries = coverage.skippedEntries
        consentGuardedEntries = coverage.consentGuardedEntries
    }

    var claimsCompleteCoverage: Bool {
        terminal == .completed
            && issueReasons.isEmpty
            && unavailableEntries == 0
            && skippedEntries == 0
    }

    var isVisible: Bool { !claimsCompleteCoverage || consentGuardedEntries > 0 }

    var reasonLabels: [String] {
        issueReasons.map(\.storageIssueLabel)
    }

    var title: String {
        Self.title(for: terminal)
    }

    static func title(for terminal: FfiScanTerminal) -> String {
        switch terminal {
        case .cancelled:
            return String(localized: "storage.coverage.cancelled", defaultValue: "Scan cancelled — showing confirmed results")
        case .partial:
            return String(localized: "storage.coverage.partial", defaultValue: "Some locations could not be reviewed")
        case .unsupported:
            return String(localized: "storage.coverage.unsupported", defaultValue: "Full coverage is unavailable")
        case .completed:
            return String(localized: "storage.coverage.incomplete", defaultValue: "Coverage is incomplete")
        }
    }
}

extension FfiScanIssueReason {
    /// Storage-local presentation; shared core diagnostic labels stay unchanged.
    var storageIssueLabel: String {
        String(localized: String.LocalizationValue(protectionLabel))
    }
}

/// A scan that did not read everything, said as one grey line: a gap in coverage is not a risk.
/// The reasons, in plain words, and the counts are folded under Details.
struct StorageCoverageBanner: View {
    let presentation: StorageCoveragePresentation
    @State private var showsDetails = false

    var body: some View {
        if presentation.isVisible {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                if presentation.consentGuardedEntries > 0 {
                    Label(String(localized: "storage.consentGuarded"), systemImage: "lock.shield")
                        .font(Theme.Font.body)
                        .foregroundStyle(Theme.textSecondary)
                        .accessibilityIdentifier("storage.consentGuarded")
                }
                if !presentation.claimsCompleteCoverage {
                    HStack(spacing: Theme.Spacing.md) {
                        Label(presentation.terminal == .cancelled ? presentation.title : String(localized: "result.note.someUnchecked"),
                              systemImage: "info.circle")
                            .font(Theme.Font.body)
                            .foregroundStyle(Theme.textSecondary)
                        Spacer(minLength: 0)
                        ResultDetailsToggle(isExpanded: $showsDetails, identifier: "storage.coverage.detailsToggle")
                    }
                }
                if showsDetails {
                    ForEach(FfiScanIssueReason.plainLabels(presentation.issueReasons), id: \.self) { label in
                        ResultDetailLine(text: label)
                    }
                    ResultDetailLine(text: counts)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Theme.Spacing.md)
            .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.textPrimary.opacity(0.04)))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("storage.coverage.incomplete")
        }
    }

    private var counts: String {
        var parts = [String(format: String(localized: "storage.coverage.reviewed", defaultValue: "%llu reviewed"),
                            presentation.reviewedEntries)]
        if presentation.unavailableEntries > 0 {
            parts.append(String(format: String(localized: "storage.coverage.unavailable", defaultValue: "%llu unavailable"),
                                presentation.unavailableEntries))
        }
        if presentation.skippedEntries > 0 {
            parts.append(String(format: String(localized: "storage.coverage.skipped", defaultValue: "%llu skipped"),
                                presentation.skippedEntries))
        }
        return parts.joined(separator: " · ")
    }
}
