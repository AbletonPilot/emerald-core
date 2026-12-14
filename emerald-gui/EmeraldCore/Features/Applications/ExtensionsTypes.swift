import SwiftUI

// MARK: - Flow State

extension ExtensionsView {
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case error
    }
}

// MARK: - Category Tab

extension ExtensionsView {
    enum CategoryTab: String, CaseIterable, Identifiable {
        case all = "All"
        case safari = "Safari Extensions"
        case spotlight = "Spotlight Plugins"
        case quickLook = "QuickLook Plugins"
        case internet = "Internet Plugins"
        case preferencePane = "Preference Panes"
        case chrome = "Chrome/Chromium Extensions"
        case firefox = "Firefox Add-ons"

        var id: String { rawValue }

        var label: String {
            switch self {
            case .all:            return String(localized: "extensions.tab.all")
            case .safari:         return String(localized: "extensions.tab.safari")
            case .spotlight:      return String(localized: "extensions.tab.spotlight")
            case .quickLook:      return String(localized: "extensions.tab.quickLook")
            case .internet:       return String(localized: "extensions.tab.internet")
            case .preferencePane: return String(localized: "extensions.tab.preferencePane")
            case .chrome:         return String(localized: "extensions.tab.chrome")
            case .firefox:        return String(localized: "extensions.tab.firefox")
            }
        }

        var icon: String {
            switch self {
            case .all:            return "square.grid.2x2"
            case .safari:         return "safari"
            case .spotlight:      return "magnifyingglass"
            case .quickLook:      return "eye"
            case .internet:       return "network"
            case .preferencePane: return "gearshape"
            case .chrome:         return "puzzlepiece.extension"
            case .firefox:        return "flame"
            }
        }

        var color: Color {
            switch self {
            case .all:            return Theme.applications
            case .safari:         return .blue
            case .spotlight:      return .purple
            case .quickLook:      return .teal
            case .internet:       return .orange
            case .preferencePane: return .gray
            case .chrome:         return .green
            case .firefox:        return .orange
            }
        }

        /// Match against the FFI category string returned from Rust
        func matches(_ ffiCategory: String) -> Bool {
            switch self {
            case .all:            return true
            case .safari:         return ffiCategory == "Safari Extensions"
            case .spotlight:      return ffiCategory == "Spotlight Plugins"
            case .quickLook:      return ffiCategory == "QuickLook Plugins"
            case .internet:       return ffiCategory == "Internet Plugins"
            case .preferencePane: return ffiCategory == "Preference Panes"
            case .chrome:         return ffiCategory == "Chrome/Chromium Extensions"
            case .firefox:        return ffiCategory == "Firefox Add-ons"
            }
        }

        /// Category tab matching an FFI category string
        static func from(ffiCategory: String) -> CategoryTab {
            switch ffiCategory {
            case "Safari Extensions":          return .safari
            case "Spotlight Plugins":          return .spotlight
            case "QuickLook Plugins":          return .quickLook
            case "Internet Plugins":           return .internet
            case "Preference Panes":           return .preferencePane
            case "Chrome/Chromium Extensions": return .chrome
            case "Firefox Add-ons":            return .firefox
            default:                           return .all
            }
        }
    }
}

// MARK: - Remove State

extension ExtensionsView {
    enum RemoveState: Equatable {
        case idle
        case removing
        case removed
        case failed(String)
    }
}
