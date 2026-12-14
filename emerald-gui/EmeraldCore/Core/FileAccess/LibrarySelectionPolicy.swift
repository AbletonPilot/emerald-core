import Foundation

/// Which saved folder counts as the user's Library for System Junk, Dev Junk, Mail and AI Workspace:
/// only `~/Library` itself, or a synthetic fixture path in DEBUG verification runs.
struct LibrarySelectionPolicy: Equatable, Sendable {
    let allowedCanonicalPaths: Set<String>

    init(allowedCanonicalPaths: Set<String>) {
        self.allowedCanonicalPaths = Set(
            allowedCanonicalPaths.map(Self.canonicalPath(for:))
        )
    }

    func accepts(_ display: FolderAccessDisplay) -> Bool {
        allowedCanonicalPaths.contains(display.canonicalPath)
    }

    static func production(
        homeDirectory: URL = FileManager.userHomeDirectory,
        arguments: [String] = CommandLine.arguments
    ) -> Self {
        var allowedPaths = [
            homeDirectory.appendingPathComponent("Library", isDirectory: true).path,
        ]

        #if DEBUG
        if let fixturePath = debugVerificationLibraryPath(in: arguments) {
            allowedPaths.append(fixturePath)
        }
        #endif

        return Self(allowedCanonicalPaths: Set(allowedPaths))
    }

    private static func canonicalPath(for path: String) -> String {
        URL(fileURLWithPath: path, isDirectory: true)
            .resolvingSymlinksInPath()
            .standardizedFileURL
            .path
    }

    #if DEBUG
    private static func debugVerificationLibraryPath(in arguments: [String]) -> String? {
        guard let flagIndex = arguments.firstIndex(of: "-verificationLibrary") else {
            return nil
        }
        let valueIndex = arguments.index(after: flagIndex)
        guard arguments.indices.contains(valueIndex) else { return nil }
        let path = arguments[valueIndex]
        guard path.hasPrefix("/") else { return nil }
        return path
    }
    #endif
}
