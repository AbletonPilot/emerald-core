import Foundation

/// UserDefaults suites for tests, kept in this test process's temporary folder. An absolute-path
/// suite name is stored at that path, never in the app's Library/Preferences, and `remove` also
/// deletes the file: `removePersistentDomain` alone leaves an empty plist behind.
enum IsolatedDefaults {
    static let folder = FileManager.default.temporaryDirectory
        .appendingPathComponent("EmeraldCoreTestDefaults", isDirectory: true)

    static func suiteName(_ prefix: String) -> String {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appendingPathComponent("\(prefix).\(UUID().uuidString)").path
    }

    static func remove(_ suiteName: String) {
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        try? FileManager.default.removeItem(atPath: suiteName + ".plist")
    }
}
