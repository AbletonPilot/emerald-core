import Foundation

struct FolderPickerPolicy: Equatable, Sendable {
    let canChooseFiles: Bool
    let canChooseDirectories: Bool
    let allowsMultipleSelection: Bool
    let resolvesAliases: Bool
    let canCreateDirectories: Bool
}

enum FolderSelectionOutcome: Equatable, Sendable {
    case selected(URL)
    case cancelled
}

enum FolderAccessRequestResult: Equatable, Sendable {
    case granted(FolderAccessGrant)
    case cancelled
    case failed(AccessState)
}

@MainActor
protocol FolderSelectionProviding: Sendable {
    func selectFolder() async -> FolderSelectionOutcome
    /// Opens at `directory` with `message` when given; pickers without a panel just select.
    func selectFolder(startingAt directory: URL?, message: String?) async -> FolderSelectionOutcome
    /// The same, listing dot-folders such as `~/.claude` when `showingHiddenFiles`.
    func selectFolder(startingAt directory: URL?, message: String?, showingHiddenFiles: Bool) async -> FolderSelectionOutcome
}

extension FolderSelectionProviding {
    func selectFolder(startingAt directory: URL?, message: String?) async -> FolderSelectionOutcome {
        await selectFolder()
    }

    func selectFolder(startingAt directory: URL?, message: String?, showingHiddenFiles: Bool) async -> FolderSelectionOutcome {
        await selectFolder(startingAt: directory, message: message)
    }
}
