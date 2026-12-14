import AppKit
import SwiftUI

/// Names the folders macOS kept Emerald Core out of, in plain words, with a button to the
/// place in System Settings where the user can allow them.
struct MacPrivacyNotice: View {
    let blocked: [ProtectedHomeFolder]

    static let settingsURL = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders")!

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Label {
                Text(String(format: String(localized: "macPrivacy.blocked"),
                            ListFormatter.localizedString(byJoining: blocked.map(\.name))))
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "hand.raised.fill").foregroundStyle(Theme.warning)
            }
            .font(Theme.Font.caption)
            .foregroundStyle(Theme.textPrimary)
            Button(String(localized: "macPrivacy.openSettings")) {
                NSWorkspace.shared.open(Self.settingsURL)
            }
            .accessibilityIdentifier("macPrivacy.openSettings")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("macPrivacy.notice")
    }
}
