import SwiftUI
import EmeraldRustFFI

/// Individual threat row component showing a redacted finding plus optional,
/// sanitized local-only display metadata and per-row action controls. Display
/// strings never authorize actions; execution stays bound to opaque finding IDs.
///
/// Extracted from ``MalwareRemovalView`` as a standalone reusable component
/// for consistent threat display across the protection feature.
///
/// ## Features
/// - Selection checkbox with visual highlighting
/// - Severity dot indicator + capsule badge (color-coded)
/// - Category badge via ``CategoryBadge``
/// - Expandable provenance detail section
/// - Per-row quick action button (quarantine)
/// - Context menu with quarantine only
/// - Hover state highlighting
/// - Full VoiceOver accessibility support
///
/// ## Usage
/// ```swift
/// ThreatRow(
///     threat: threat,
///     isSelected: selectedThreats.contains(threat.findingId),
///     onToggleSelection: { toggleSelection(threat.findingId) },
///     onAction: { action in handleAction(threat, action) }
/// )
/// ```
struct ThreatRow: View {

    // MARK: - Properties

    /// The threat data from the Rust FFI layer
    let threat: FfiThreatInfo

    /// Optional display-only metadata returned for this exact opaque finding
    /// ID. It never participates in remediation routing.
    var display: FfiProtectionItemDisplay? = nil

    /// Whether this threat is currently selected for batch action
    let isSelected: Bool

    /// Callback when the user toggles selection (checkbox or tap)
    let onToggleSelection: () -> Void

    /// Callback when the user triggers an action on this specific threat
    let onAction: (FfiQuarantineAction) -> Void

    // MARK: - Environment

    @Environment(AppState.self) private var appState

    // MARK: - State

    @State private var isExpanded = false
    @State private var isHovered = false

    @Environment(\.emeraldReduceMotion) private var reduceMotion

    // MARK: - Body

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            mainRow
            if isExpanded {
                detailSection
                    .motionAwareTransition(.opacity.combined(with: .move(edge: .top)))
            }
        }
        .background(rowBackground)
        .overlay(rowBorder)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .contentShape(Rectangle())
        .onTapGesture { if !threat.excluded { onToggleSelection() } }
        .onHover { hovering in
            withMotionAwareAnimation(.easeInOut(duration: 0.15), reduceMotion: reduceMotion) {
                isHovered = hovering
            }
        }
        .contextMenu { contextMenuItems }
        // Keep row identity available to VoiceOver while preserving the
        // checkbox and disclosure button as independently operable controls.
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilityDescription)
        .accessibilityHint(String(localized: isSelected ? "threatRow.a11yHint.selected" : "threatRow.a11yHint.unselected"))
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    // MARK: - Main Row

    private var mainRow: some View {
        HStack(spacing: Theme.Spacing.md) {
            selectionToggle
            threatInfo
            Spacer(minLength: Theme.Spacing.sm)
            trailingControls
        }
        .padding(Theme.Spacing.md)
    }

    // MARK: - Selection Toggle

    private var selectionToggle: some View {
        Toggle("", isOn: Binding(
            get: { isSelected },
            set: { _ in onToggleSelection() }
        ))
        .toggleStyle(LightCheckboxStyle())
        .disabled(threat.excluded)
        .accessibilityLabel(String(format: String(localized: "common.selectItem"), selectionLabel))
    }

    // MARK: - Threat Info

    private var threatInfo: some View {
        VStack(alignment: .leading, spacing: 2) {
            nameAndCategoryRow
            locationRow
            if threat.excluded {
                Label(String(localized: "malware.excluded.short"), systemImage: "nosign")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .help(String(localized: "malware.excluded.detail"))
                    .accessibilityIdentifier("malware.threat.excluded")
            }
            if !isExpanded {
                Text(threat.reason.protectionLabel)
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }
        }
    }

    private var nameAndCategoryRow: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(displayName)
                .font(Theme.Font.cardTitle)
                .lineLimit(2)
                .help(displayName)
                .accessibilityLabel(displayName)
                .layoutPriority(1)

            HStack(spacing: Theme.Spacing.sm) {
                Text(threat.threatFamily)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)

                CategoryBadge(label: threat.threatType.protectionLabel, category: .protection, size: .compact)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
    }

    private var locationRow: some View {
        VStack(alignment: .leading, spacing: 1) {
            if let parent = validatedDisplay?.originalParentPath, !parent.isEmpty {
                Text(parent)
                    .help(parent)
                    .accessibilityLabel(parent)
            } else {
                Text(String(localized: "protection.fileDetails.unavailable"))
                    .accessibilityLabel(String(localized: "protection.fileDetails.unavailable"))
            }
        }
            .font(.system(size: 11))
            .foregroundStyle(Theme.textSecondary)
            .lineLimit(2)
            .truncationMode(.middle)
    }

    // MARK: - Trailing Controls

    private var trailingControls: some View {
        HStack(spacing: Theme.Spacing.sm) {
            // Calm severity: dot + word, not a filled alarm pill — the
            // row already sits on a red-module screen.
            HStack(spacing: 4) {
                Circle()
                    .fill(ThreatRow.severityColor(threat.confidence))
                    .frame(width: 6, height: 6)
                Text(threat.confidence.protectionLabel)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(ThreatRow.severityColor(threat.confidence))
            }
            .accessibilityHidden(true)

            expandButton
            if !threat.excluded {
                quickActionButton
                    .opacity(isHovered || isExpanded ? 1 : 0)
                    .motionAwareAnimation(.easeOut(duration: 0.15), value: isHovered)
            }
        }
    }

    /// Disclosure triangle to expand/collapse detail section
    private var expandButton: some View {
        Button {
            withMotionAwareAnimation(.spring(response: 0.3, dampingFraction: 0.8), reduceMotion: reduceMotion) {
                isExpanded.toggle()
            }
        } label: {
            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Theme.textSecondary)
                .frame(width: Theme.IconSize.compact, height: Theme.IconSize.compact)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(localized: isExpanded ? "common.collapseDetails" : "common.expandDetails"))
    }

    /// Per-row quick action button for immediate quarantine
    private var quickActionButton: some View {
        Button {
            onAction(.quarantine)
        } label: {
            Image(systemName: "lock.shield")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Theme.protection)
                .frame(width: 26, height: 26)
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.sm)
                        .fill(Theme.protection.opacity(0.10))
                )
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "threatRow.quarantine.a11y"), threat.threatFamily))
        .help(String(localized: "threatRow.quarantine.help"))
    }

    // MARK: - Detail Section

    private var detailSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Divider()
                .padding(.horizontal, Theme.Spacing.md)

            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                detailField(
                    label: String(localized: "threatRow.detail.category"),
                    value: threat.threatType.protectionLabel
                )
                detailField(label: "Signal", value: threat.signal.protectionLabel)
                detailField(label: "Definition", value: threat.definitionVersion, monospaced: true)
                detailField(label: String(localized: "threatRow.detail.description"), value: threat.reason.protectionLabel)
                detailField(label: String(localized: "threatRow.detail.severity"), value: threat.confidence.protectionLabel)
            }
            .padding(.horizontal, Theme.Spacing.lg)
            .padding(.bottom, Theme.Spacing.md)
        }
    }

    private func detailField(label: String, value: String, monospaced: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(.tertiary)
                .textCase(.uppercase)

            Group {
                if monospaced {
                    Text(value)
                        .font(.system(size: 11, design: .monospaced))
                } else {
                    Text(value)
                        .font(Theme.Font.caption)
                }
            }
            .foregroundStyle(Theme.textSecondary)
            .textSelection(.enabled)
        }
    }

    // MARK: - Context Menu

    @ViewBuilder
    private var contextMenuItems: some View {
        if threat.excluded {
            Text(String(localized: "malware.excluded.short"))
        } else {
            Button {
                onAction(.quarantine)
            } label: {
                Label(String(localized: "malware.action.quarantine"), systemImage: "lock.shield")
            }

            Divider()

            Button {
                onToggleSelection()
            } label: {
                Label(
                    String(localized: isSelected ? "common.deselect" : "common.select"),
                    systemImage: isSelected ? "checkmark.circle.fill" : "circle"
                )
            }
        }
    }

    // MARK: - Background & Border

    private var rowBackground: some View {
        RoundedRectangle(cornerRadius: Theme.Radius.md)
            .fill(rowFillColor)
    }

    private var rowBorder: some View {
        RoundedRectangle(cornerRadius: Theme.Radius.md)
            .stroke(rowStrokeColor, lineWidth: 1)
    }

    private var rowFillColor: Color {
        if isSelected {
            return Theme.protection.opacity(0.10)
        }
        if isHovered {
            return Theme.protection.opacity(0.05)
        }
        return Color.white.opacity(0.03)
    }

    private var rowStrokeColor: Color {
        if isSelected {
            return Theme.protection.opacity(0.3)
        }
        if isHovered {
            return Color.gray.opacity(0.25)
        }
        return Color.gray.opacity(0.15)
    }

    // MARK: - Accessibility

    private var accessibilityDescription: String {
        var parts: [String] = []
        parts.append(threat.threatFamily)
        parts.append(String(format: String(localized: "threatRow.a11y.severity"), threat.confidence.protectionLabel))
        parts.append(threat.threatType.protectionLabel)
        parts.append(displayName)
        if threat.excluded { parts.append(String(localized: "malware.excluded.short")) }
        if let parent = validatedDisplay?.originalParentPath, !parent.isEmpty {
            parts.append(parent)
        } else {
            parts.append(String(localized: "protection.fileDetails.unavailable"))
        }
        return parts.joined(separator: ", ")
    }

    private var validatedDisplay: FfiProtectionItemDisplay? {
        guard let display, display.itemId == threat.findingId else { return nil }
        return display
    }

    private var displayName: String {
        guard let fileName = validatedDisplay?.fileName, !fileName.isEmpty else {
            return EngineItemLabel.localized(threat.safeLabel)
        }
        return fileName
    }

    private var selectionLabel: String {
        guard validatedDisplay?.fileName.isEmpty == false else { return EngineItemLabel.localized(threat.safeLabel) }
        return displayName
    }

    // MARK: - Static Helpers

    /// Map typed severity to display color.
    ///
    /// Shared across ThreatRow and MalwareRemovalView for consistency.
    static func severityColor(_ severity: FfiThreatConfidence) -> Color {
        switch severity {
        case .low: return Theme.success
        case .medium: return Theme.warning
        case .high: return Theme.danger
        }
    }
}

// MARK: - Previews

#Preview("Default") {
    VStack(spacing: 8) {
        ThreatRow(
            threat: FfiThreatInfo(
                findingId: "fixture-1", safeLabel: "Detected persistence item",
                threatFamily: "OSX/Genieo", threatType: .adware,
                signal: .yara, definitionVersion: "fixture-v1",
                reason: .contentSignatureMatch, confidence: .medium,
                remediationAvailable: true
            ),
            display: nil,
            isSelected: false,
            onToggleSelection: {},
            onAction: { _ in }
        )

        ThreatRow(
            threat: FfiThreatInfo(
                findingId: "fixture-2", safeLabel: "Detected application item",
                threatFamily: "OSX/MacCleaner", threatType: .potentiallyUnwantedApplication,
                signal: .behavioralHeuristic, definitionVersion: "fixture-v1",
                reason: .behavioralRiskMatch, confidence: .low,
                remediationAvailable: true
            ),
            display: nil,
            isSelected: true,
            onToggleSelection: {},
            onAction: { _ in }
        )

        ThreatRow(
            threat: FfiThreatInfo(
                findingId: "fixture-3", safeLabel: "Detected item",
                threatFamily: "OSX/Shlayer.A", threatType: .trojan,
                signal: .emeraldSignature, definitionVersion: "fixture-v1",
                reason: .definitionMatch, confidence: .high,
                remediationAvailable: true
            ),
            isSelected: true,
            onToggleSelection: {},
            onAction: { _ in }
        )

        ThreatRow(
            threat: FfiThreatInfo(
                findingId: "fixture-4", safeLabel: "Detected persistence item",
                threatFamily: "OSX/CoinMiner.B", threatType: .cryptominer,
                signal: .gatekeeper, definitionVersion: "fixture-v1",
                reason: .platformTrustRejection, confidence: .high,
                remediationAvailable: true
            ),
            isSelected: false,
            onToggleSelection: {},
            onAction: { _ in }
        )
    }
    .padding()
    .frame(width: 700)
    .environment(AppState())
}

#Preview("Severity Levels") {
    VStack(spacing: 8) {
        ForEach([FfiThreatConfidence.low, .medium, .high], id: \.self) { severity in
            ThreatRow(
                threat: FfiThreatInfo(
                    findingId: "fixture-\(severity)", safeLabel: "Detected item",
                    threatFamily: "Test.\(severity.protectionLabel)", threatType: .malware,
                    signal: .emeraldSignature, definitionVersion: "fixture-v1",
                    reason: .definitionMatch, confidence: severity,
                    remediationAvailable: true
                ),
                isSelected: severity == .high,
                onToggleSelection: {},
                onAction: { _ in }
            )
        }
    }
    .padding()
    .frame(width: 700)
    .environment(AppState())
}
