import SwiftUI

struct StorageSelectionPresentation: Equatable {
    let selectedCount: Int
    let selectedBytes: UInt64

    var isVisible: Bool { selectedCount > 0 }

    var primaryActionTitle: String {
        String(localized: "storage.reviewAndTrash", defaultValue: "Review & Trash")
    }
}
