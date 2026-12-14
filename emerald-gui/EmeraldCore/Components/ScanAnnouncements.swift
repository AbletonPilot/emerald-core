import SwiftUI

/// What a tool's scan or cleanup is doing, in the terms VoiceOver should hear.
enum ScanAnnouncementPhase: Equatable {
    case idle
    case scanning
    /// The scan ended with results to review; the summary is optional.
    case finished(String?)
    case stopped
    case failed
    case cleaning
    case cleaned

    /// The spoken line for entering this phase, or nil for phases that need none.
    func message(tool: String) -> String? {
        switch self {
        case .idle:
            return nil
        case .scanning:
            return String(format: String(localized: "a11y.scan.started"), tool)
        case .finished(let summary?) where !summary.isEmpty:
            return String(format: String(localized: "a11y.scan.finishedSummary"), tool, summary)
        case .finished:
            return String(format: String(localized: "a11y.scan.finished"), tool)
        case .stopped:
            return String(format: String(localized: "a11y.scan.stopped"), tool)
        case .failed:
            return String(format: String(localized: "a11y.scan.failed"), tool)
        case .cleaning:
            return String(format: String(localized: "a11y.clean.started"), tool)
        case .cleaned:
            return String(format: String(localized: "a11y.clean.finished"), tool)
        }
    }
}

extension View {
    /// Tells VoiceOver when a scan or cleanup starts, ends, stops or fails: once per
    /// change of phase, never for progress ticks, so it never floods speech.
    func announcesScan(_ phase: ScanAnnouncementPhase, tool: String) -> some View {
        onChange(of: phase) { old, new in
            guard old != new, let text = new.message(tool: tool) else { return }
            var announcement = AttributedString(text)
            announcement.accessibilitySpeechAnnouncementPriority = .high
            AccessibilityNotification.Announcement(announcement).post()
        }
    }
}
