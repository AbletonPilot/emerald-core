import XCTest
@testable import EmeraldCore

final class LibrarySelectionPolicyTests: XCTestCase {
    func testProductionPolicyAcceptsTheUsersRealLibraryInsideTheSandbox() throws {
        // These tests run hosted in the sandboxed app, where the Foundation home
        // directory is the app container rather than the user's home.
        let passwordEntry = try XCTUnwrap(getpwuid(getuid()))
        let realLibrary = URL(fileURLWithPath: String(cString: passwordEntry.pointee.pw_dir))
            .appendingPathComponent("Library", isDirectory: true)
        let display = FolderAccessDisplay(
            grantID: "library",
            displayName: "Library",
            displayPath: "~/Library",
            canonicalPath: realLibrary.resolvingSymlinksInPath().standardizedFileURL.path,
            state: .granted
        )
        XCTAssertTrue(LibrarySelectionPolicy.production(arguments: []).accepts(display))
    }
}
