import AppKit
import Combine
import Foundation

enum TrashAccessState: Equatable, Sendable {
    case idle
    case checking
    case selecting
    case readable(TrashAccessSnapshot)
    case needsSelection
    case accessFailed
    case cancelled
    case settingsOpenFailed
}

@MainActor
protocol TrashSettingsOpening: Sendable {
    func openFullDiskAccessSettings() -> Bool
}

@MainActor
struct WorkspaceTrashSettingsOpener: TrashSettingsOpening {
    func openFullDiskAccessSettings() -> Bool {
        guard let url = URL(
            string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
        ) else {
            return false
        }
        return NSWorkspace.shared.open(url)
    }
}

@MainActor
final class TrashAccessViewModel: ObservableObject {
    @Published private(set) var state: TrashAccessState = .idle
    @Published private(set) var snapshot: TrashAccessSnapshot?
    @Published private(set) var hasSavedAccess = false

    private let service: any TrashAccessServicing
    private let picker: any FolderSelectionProviding
    private let settingsOpener: any TrashSettingsOpening

    init(
        service: any TrashAccessServicing,
        picker: any FolderSelectionProviding,
        settingsOpener: any TrashSettingsOpening
    ) {
        self.service = service
        self.picker = picker
        self.settingsOpener = settingsOpener
    }

    var isBusy: Bool {
        state == .checking || state == .selecting
    }

    func openSettings() {
        guard !isBusy else { return }
        if !settingsOpener.openFullDiskAccessSettings() {
            state = .settingsOpenFailed
        }
    }

    func checkAccess() async {
        guard !isBusy else { return }
        snapshot = nil
        state = .checking
        do {
            let verified = try await service.checkSavedAccess()
            snapshot = verified
            hasSavedAccess = true
            state = .readable(verified)
        } catch {
            hasSavedAccess = (error as? TrashAccessError) != .noSavedAccess
            state = Self.failureState(for: error)
        }
    }

    func chooseAndCheck() async {
        guard !isBusy else { return }
        snapshot = nil
        state = .selecting
        switch await picker.selectFolder() {
        case .cancelled:
            state = .cancelled
        case .selected(let url):
            state = .checking
            do {
                let verified = try await service.saveSelection(url)
                snapshot = verified
                hasSavedAccess = true
                state = .readable(verified)
            } catch {
                state = Self.failureState(for: error)
            }
        }
    }

    func forgetAccess() {
        guard !isBusy else { return }
        snapshot = nil
        do {
            try service.forgetAccess()
            hasSavedAccess = false
            state = .idle
        } catch {
            state = .accessFailed
        }
    }

    static func makeDefault() -> TrashAccessViewModel {
        let service = FoundationTrashAccessService()
        let picker = OpenPanelFolderPicker(
            initialDirectoryURL: try? service.suggestedRoot().deletingLastPathComponent(),
            prompt: String(localized: "trashAccess.panel.choose"),
            message: String(localized: "trashAccess.panel.message"),
            showsHiddenFiles: true
        )
        return TrashAccessViewModel(
            service: service,
            picker: picker,
            settingsOpener: WorkspaceTrashSettingsOpener()
        )
    }

    private static func failureState(for error: Error) -> TrashAccessState {
        switch error as? TrashAccessError {
        case .noSavedAccess, .staleBookmark:
            return .needsSelection
        default:
            return .accessFailed
        }
    }
}
