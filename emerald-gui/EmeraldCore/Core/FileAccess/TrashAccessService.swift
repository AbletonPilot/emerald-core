import Darwin
import Foundation

struct TrashAccessSnapshot: Equatable, Sendable {
    let displayPath: String
    let itemCount: Int
}

enum TrashAccessError: Error, Equatable, Sendable {
    case noSavedAccess
    case staleBookmark
    case accessDenied
    case invalidRoot
    case unavailable
    case readFailed
    case persistenceFailure
}

protocol TrashAccessServicing: Sendable {
    func suggestedRoot() throws -> URL
    func saveSelection(_ url: URL) async throws -> TrashAccessSnapshot
    func checkSavedAccess() async throws -> TrashAccessSnapshot
    func forgetAccess() throws
}

protocol TrashRootProviding: Sendable {
    func suggestedRoot() throws -> URL
}

protocol TrashRootValidating: Sendable {
    func validateCurrentUserTrash(_ url: URL) throws
}

protocol TrashItemCounting: Sendable {
    func countImmediateChildren(at url: URL) async throws -> Int
}

struct FoundationCurrentUserTrashRootProvider: TrashRootProviding {
    func suggestedRoot() throws -> URL {
        guard let home = FileManager.default.homeDirectory(forUser: NSUserName()) else {
            throw TrashAccessError.unavailable
        }
        return home.appendingPathComponent(".Trash", isDirectory: true)
    }
}

struct FoundationTrashRootValidator: TrashRootValidating {
    private let rootProvider: any TrashRootProviding

    init(rootProvider: any TrashRootProviding = FoundationCurrentUserTrashRootProvider()) {
        self.rootProvider = rootProvider
    }

    func validateCurrentUserTrash(_ url: URL) throws {
        guard url.isFileURL else { throw TrashAccessError.invalidRoot }
        let expectedRoot = try rootProvider.suggestedRoot().standardizedFileURL
        let selectedRoot = url.standardizedFileURL
        guard selectedRoot.path == expectedRoot.path else {
            throw TrashAccessError.invalidRoot
        }

        var status = stat()
        guard lstat(selectedRoot.path, &status) == 0 else {
            throw TrashAccessError.unavailable
        }
        let kind = status.st_mode & S_IFMT
        guard kind != S_IFLNK,
              kind == S_IFDIR,
              status.st_uid == getuid() else {
            throw TrashAccessError.invalidRoot
        }

        var relationship: FileManager.URLRelationship = .other
        do {
            try FileManager.default.getRelationship(
                &relationship,
                of: .trashDirectory,
                in: [],
                toItemAt: selectedRoot
            )
        } catch {
            throw TrashAccessError.unavailable
        }
        guard relationship == .same else {
            throw TrashAccessError.invalidRoot
        }
    }
}

struct FoundationTrashItemCounter: TrashItemCounting {
    func countImmediateChildren(at url: URL) async throws -> Int {
        try await Task.detached(priority: .userInitiated) {
            try FileManager.default.contentsOfDirectory(
                at: url,
                includingPropertiesForKeys: nil,
                options: []
            ).count
        }.value
    }
}

final class FoundationTrashAccessService: TrashAccessServicing, Sendable {
    static let storageKey = "appStore.trashAccess.bookmark.v1"

    private let rootProvider: any TrashRootProviding
    private let rootValidator: any TrashRootValidating
    private let counter: any TrashItemCounting
    private let persistence: any BookmarkRegistryPersisting
    private let codec: any SecurityScopedBookmarkCoding
    private let resourceAccess: any SecurityScopedResourceAccessing

    init(
        rootProvider: any TrashRootProviding = FoundationCurrentUserTrashRootProvider(),
        rootValidator: (any TrashRootValidating)? = nil,
        counter: any TrashItemCounting = FoundationTrashItemCounter(),
        persistence: any BookmarkRegistryPersisting = UserDefaultsBookmarkRegistryPersistence(
            storageKey: FoundationTrashAccessService.storageKey
        ),
        codec: any SecurityScopedBookmarkCoding = FoundationSecurityScopedBookmarkCodec(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess()
    ) {
        self.rootProvider = rootProvider
        self.rootValidator = rootValidator ?? FoundationTrashRootValidator(rootProvider: rootProvider)
        self.counter = counter
        self.persistence = persistence
        self.codec = codec
        self.resourceAccess = resourceAccess
    }

    func suggestedRoot() throws -> URL {
        try rootProvider.suggestedRoot()
    }

    func saveSelection(_ url: URL) async throws -> TrashAccessSnapshot {
        guard let lease = SecurityScopedAccessLease.start(
            url: url,
            resourceAccess: resourceAccess
        ) else {
            throw TrashAccessError.accessDenied
        }
        defer { lease.release() }

        let snapshot = try await validateAndRead(url)
        try Task.checkCancellation()
        let bookmark: Data
        do {
            bookmark = try codec.createBookmark(for: url)
        } catch {
            throw TrashAccessError.persistenceFailure
        }
        try Task.checkCancellation()
        do {
            try persistence.saveRegistryData(bookmark)
        } catch {
            throw TrashAccessError.persistenceFailure
        }
        return snapshot
    }

    func checkSavedAccess() async throws -> TrashAccessSnapshot {
        let storedBookmark: Data
        do {
            guard let data = try persistence.loadRegistryData() else {
                throw TrashAccessError.noSavedAccess
            }
            storedBookmark = data
        } catch let error as TrashAccessError {
            throw error
        } catch {
            throw TrashAccessError.persistenceFailure
        }

        let resolution: BookmarkResolution
        do {
            resolution = try codec.resolveBookmark(storedBookmark)
        } catch {
            throw TrashAccessError.unavailable
        }
        guard !resolution.isStale else {
            throw TrashAccessError.staleBookmark
        }
        guard let lease = SecurityScopedAccessLease.start(
            url: resolution.url,
            resourceAccess: resourceAccess
        ) else {
            throw TrashAccessError.accessDenied
        }
        defer { lease.release() }
        return try await validateAndRead(resolution.url)
    }

    func forgetAccess() throws {
        do {
            try persistence.saveRegistryData(nil)
        } catch {
            throw TrashAccessError.persistenceFailure
        }
    }

    private func validateAndRead(_ url: URL) async throws -> TrashAccessSnapshot {
        try Task.checkCancellation()
        try rootValidator.validateCurrentUserTrash(url)
        try Task.checkCancellation()
        let count: Int
        do {
            count = try await counter.countImmediateChildren(at: url)
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as TrashAccessError {
            throw error
        } catch {
            throw TrashAccessError.readFailed
        }
        try Task.checkCancellation()
        return TrashAccessSnapshot(displayPath: url.path, itemCount: count)
    }
}
