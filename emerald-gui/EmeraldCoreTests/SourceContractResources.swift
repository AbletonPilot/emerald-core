import Foundation

/// Build-time source snapshots for static contracts; never read the checkout
/// or request filesystem permissions from the sandboxed XCTest host.
final class SourceContractResources: NSObject {
    static var root: URL { Bundle(for: SourceContractResources.self).resourceURL! }
}
