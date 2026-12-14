import SwiftUI

/// A tool's folder menu. With a home grant: "Home folder (all)" first, the other folders under
/// "Other saved folders", then "Add Folder…" with the one place a new permission is needed
/// (outside home). Without one, every saved folder in a flat list.
struct FolderChoiceMenu: View {
    let choices: [FolderAccessGrant]
    let homeID: String?
    @Binding var selection: String
    let label: (FolderAccessGrant) -> String
    let onAdd: () -> Void

    private var others: [FolderAccessGrant] { choices.filter { $0.id != homeID } }

    private func title(_ grant: FolderAccessGrant) -> String {
        grant.id == homeID ? String(localized: "folderAccess.menu.home") : label(grant)
    }

    private var selectedTitle: String {
        choices.first { $0.id == selection }.map(title) ?? String(localized: "folderAccess.none")
    }

    var body: some View {
        Menu {
            if let home = choices.first(where: { $0.id == homeID }) {
                choice(home)
                if !others.isEmpty {
                    Menu(String(localized: "folderAccess.menu.others")) {
                        ForEach(others) { choice($0) }
                    }
                }
            } else {
                ForEach(choices) { choice($0) }
            }
            Divider()
            if homeID != nil {
                Text(String(localized: "folderAccess.menu.outsideHome"))
            }
            Button(String(localized: "folderAccess.addEllipsis"), action: onAdd)
        } label: {
            Text(selectedTitle)
        }
        .accessibilityValue(selectedTitle)
    }

    private func choice(_ grant: FolderAccessGrant) -> some View {
        Button {
            selection = grant.id
        } label: {
            if grant.id == selection {
                Label(title(grant), systemImage: "checkmark")
            } else {
                Text(title(grant))
            }
        }
    }
}
