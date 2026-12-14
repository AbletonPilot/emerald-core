import SwiftUI
import EmeraldRustFFI

// MARK: - Flow State

extension SpeedView {
    enum FlowState: Equatable {
        case idle
        case diagnosing
        case results
        case optimizing
        case completed
        case error
    }
}

// MARK: - Score & Priority Mapping Helpers

extension SpeedView {
    /// Map the only commercial-v1 recommendations to Rust's closed task enum.
    static func mapTitleToPerformanceTask(_ title: String) -> FfiPerformanceTask? {
        switch title {
        case "Free Up RAM":       return .freeUpMemory
        case "Flush DNS Cache":   return .flushDnsCache
        default:                  return nil
        }
    }

    /// Diagnosis with v2-deferred recommendations removed; the engine's
    /// overall score is kept as reported.
    static func v1Diagnosis(_ diagnosis: FfiSpeedDiagnosis) -> FfiSpeedDiagnosis {
        var copy = diagnosis
        copy.recommendations = diagnosis.recommendations.filter {
            mapTitleToPerformanceTask($0.title) != nil
        }
        return copy
    }

    /// Map score (0-100) to the appropriate tier color.
    static func scoreColor(for score: UInt8) -> Color {
        switch score {
        case 90...255: return Theme.scoreExcellent
        case 70..<90:  return Theme.scoreGood
        case 50..<70:  return Theme.scoreFair
        case 30..<50:  return Theme.scorePoor
        default:       return Theme.scoreCritical
        }
    }

    /// Human-readable tier label for a score.
    static func scoreTierLabel(for score: UInt8) -> String {
        switch score {
        case 90...255: return String(localized: "speedScore.excellent")
        case 70..<90:  return String(localized: "speedScore.good")
        case 50..<70:  return String(localized: "speedScore.fair")
        case 30..<50:  return String(localized: "speedScore.poor")
        default:       return String(localized: "speedScore.critical")
        }
    }

    /// Map priority string to display color.
    static func priorityColor(for priority: String) -> Color {
        switch priority {
        case "Critical": return Theme.danger
        case "High":     return Color(red: 1.00, green: 0.42, blue: 0.21)
        case "Medium":   return Theme.warning
        case "Low":      return Theme.info
        default:         return .secondary
        }
    }

    /// Map priority string to SF Symbol icon.
    static func priorityIcon(for priority: String) -> String {
        switch priority {
        case "Critical": return "exclamationmark.triangle.fill"
        case "High":     return "exclamationmark.circle.fill"
        case "Medium":   return "arrow.up.circle.fill"
        case "Low":      return "minus.circle.fill"
        default:         return "questionmark.circle"
        }
    }
}
