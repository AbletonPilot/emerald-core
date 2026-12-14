import AppKit
import Foundation
@preconcurrency import EmeraldRustFFI

/// Executes one Storage operation inside a restored security scope. Callers
/// provide only a persisted grant ID and opaque Rust node/candidate IDs.
protocol SelectedStorageAccessService: Sendable {
    func analyze(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>)

    /// A folder inside the last scan (drill, back, breadcrumb): from the kept tree, walking only
    /// a folder whose contents the scan did not keep.
    func browse(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>)

    /// Captures the deletion preview of the chosen rows right before the confirmation.
    func prepareSpaceLensCleanup(grantID: String, reviewID: String,
                                 candidateIDs: [String]) async throws -> FfiStorageCleanupPreparation

    func dispatchItemAction(
        grantID: String,
        reviewID: String,
        nodeID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult

    func excludeItem(
        grantID: String,
        reviewID: String,
        nodeID: String
    ) async throws -> FfiStorageExclusion

    /// Quick Look, Show in Finder or Copy Path for one current Large Files row.
    func dispatchLargeFileItemAction(
        grantID: String,
        candidateID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult

    /// Exclude one current Large Files row, or the folder holding it.
    func excludeLargeFile(grantID: String, candidateID: String, folder: Bool) async throws -> FfiExclusionAdd

    /// A Quick Look thumbnail of one current Large Files row, rendered while the folder
    /// is open; nil when the engine refuses the row or QuickLook can't draw it.
    func largeFileThumbnail(grantID: String, candidateID: String, cacheKey: String,
                            pointSize: CGFloat, scale: CGFloat) async -> NSImage?

    /// Show one Large Files summary folder (VM, model store, library) in Finder.
    func revealLargeFileFolder(grantID: String, folderID: String) async -> FfiStorageItemActionResult

    /// Whether each exclusion inside this saved folder still exists.
    func exclusionStates(grantID: String) async throws -> [FfiExclusionState]

    func listExclusions(grantID: String) async throws -> [FfiStorageExclusion]

    func revokeExclusion(exclusionID: String) async -> Bool

    func cleanupSpaceLens(
        grantID: String,
        reviewID: String,
        candidateIDs: [String]
    ) async throws -> FfiStorageCleanupResult

    func scanLargeFiles(
        grantID: String,
        minSizeBytes: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult

    func scanOldFiles(
        grantID: String,
        minAgeDays: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult

    func scanLargeOldFiles(
        grantID: String,
        minSizeBytes: UInt64,
        minAgeDays: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult
}

/// Production selected-folder boundary. The raw URL exists only while the
/// security-scoped bookmark is active and is passed directly to the trusted
/// Rust registrar; feature ViewModels never receive it.
final class LiveSelectedStorageAccessService: SelectedStorageAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any EmeraldServiceProtocol
    private let actionAdapter: NativeSelectedStorageItemActionAdapter

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        actionAdapter: NativeSelectedStorageItemActionAdapter = NativeSelectedStorageItemActionAdapter()
    ) {
        self.coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
        self.actionAdapter = actionAdapter
    }

    func analyze(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>) {
        let (stream, tracker) = ProgressTracker.makeStream()
        let coordinator = self.coordinator
        let registrar = self.registrar
        let engine = self.engine
        let task = Task<FfiDiskAnalysisResult, Error> {
            defer { tracker.finish() }
            return try await coordinator.withRegisteredAccess(
                grantID: grantID,
                registrar: registrar
            ) { authority in
                try await engine.analyzeSelectedRoot(
                    authorityId: authority.authorityID,
                    sourceReviewId: sourceReviewID,
                    nodeId: nodeID,
                    maxDepth: maxDepth,
                    callback: tracker,
                    cancelToken: cancelToken
                )
            }
        }
        return (stream, task)
    }

    func browse(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>) {
        let (stream, tracker) = ProgressTracker.makeStream()
        let coordinator = self.coordinator
        let registrar = self.registrar
        let engine = self.engine
        let task = Task<FfiDiskAnalysisResult, Error> {
            defer { tracker.finish() }
            return try await coordinator.withRegisteredAccess(
                grantID: grantID,
                registrar: registrar
            ) { authority in
                try await engine.browseSelectedRoot(
                    authorityId: authority.authorityID,
                    sourceReviewId: sourceReviewID,
                    nodeId: nodeID,
                    maxDepth: maxDepth,
                    callback: tracker,
                    cancelToken: cancelToken
                )
            }
        }
        return (stream, task)
    }

    func prepareSpaceLensCleanup(grantID: String, reviewID: String,
                                 candidateIDs: [String]) async throws -> FfiStorageCleanupPreparation {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.prepareSpaceLensCleanup(authorityId: authority.authorityID, reviewId: reviewID,
                                                     candidateIds: candidateIDs)
        }
    }

    func dispatchItemAction(
        grantID: String,
        reviewID: String,
        nodeID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult {
        do {
            return try await coordinator.withRegisteredAccessLease(
                grantID: grantID,
                registrar: registrar
            ) { [engine, actionAdapter] authority, securityScopeLease in
                guard let callback = actionAdapter.makeInvocationCallback(
                    retaining: securityScopeLease
                ) else {
                    return FfiStorageItemActionResult(
                        terminal: .rejected,
                        reason: .missingAuthority
                    )
                }
                defer { callback.cancel() }
                return await engine.dispatchSelectedStorageItemAction(
                    authorityId: authority.authorityID,
                    reviewId: reviewID,
                    nodeId: nodeID,
                    action: action,
                    callback: callback
                )
            }
        } catch {
            return FfiStorageItemActionResult(
                terminal: .rejected,
                reason: .missingAuthority
            )
        }
    }

    func dispatchLargeFileItemAction(
        grantID: String,
        candidateID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult {
        do {
            // The lease moves into the callback, so Quick Look keeps the folder
            // open until its panel closes and releases it then.
            return try await coordinator.withRegisteredAccessLease(
                grantID: grantID,
                registrar: registrar
            ) { [engine, actionAdapter] authority, securityScopeLease in
                guard let callback = actionAdapter.makeInvocationCallback(
                    retaining: securityScopeLease
                ) else {
                    return FfiStorageItemActionResult(terminal: .rejected, reason: .missingAuthority)
                }
                defer { callback.cancel() }
                return await engine.dispatchLargeFileItemAction(
                    authorityId: authority.authorityID,
                    candidateId: candidateID,
                    action: action,
                    callback: callback
                )
            }
        } catch {
            return FfiStorageItemActionResult(terminal: .rejected, reason: .missingAuthority)
        }
    }

    func excludeLargeFile(grantID: String, candidateID: String, folder: Bool) async throws -> FfiExclusionAdd {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.excludeLargeFileCandidate(
                authorityId: authority.authorityID, candidateId: candidateID, folder: folder)
        }
    }

    func largeFileThumbnail(grantID: String, candidateID: String, cacheKey: String,
                            pointSize: CGFloat, scale: CGFloat) async -> NSImage? {
        // The folder stays open until QuickLook has read the file; the path is used here only.
        try? await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            let capture = ThumbnailPathCapture()
            let result = await engine.dispatchLargeFileItemAction(
                authorityId: authority.authorityID, candidateId: candidateID, action: .thumbnail, callback: capture)
            guard result.terminal == .dispatched, let url = capture.url, ThumbnailPathCapture.isLocal(url) else {
                return nil
            }
            return await LargeFileThumbnailService.shared.thumbnail(
                for: url, key: cacheKey, pointSize: pointSize, scale: scale)
        }
    }

    func revealLargeFileFolder(grantID: String, folderID: String) async -> FfiStorageItemActionResult {
        do {
            return try await coordinator.withRegisteredAccessLease(
                grantID: grantID,
                registrar: registrar
            ) { [engine, actionAdapter] authority, securityScopeLease in
                guard let callback = actionAdapter.makeInvocationCallback(retaining: securityScopeLease) else {
                    return FfiStorageItemActionResult(terminal: .rejected, reason: .missingAuthority)
                }
                defer { callback.cancel() }
                return await engine.dispatchLargeFileFolderAction(
                    authorityId: authority.authorityID, folderId: folderID, action: .revealInFinder, callback: callback)
            }
        } catch {
            return FfiStorageItemActionResult(terminal: .rejected, reason: .missingAuthority)
        }
    }

    func exclusionStates(grantID: String) async throws -> [FfiExclusionState] {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.exclusionStatesSelectedRoot(authorityId: authority.authorityID)
        }
    }

    func excludeItem(
        grantID: String,
        reviewID: String,
        nodeID: String
    ) async throws -> FfiStorageExclusion {
        try await coordinator.withRegisteredAccess(
            grantID: grantID,
            registrar: registrar
        ) { [engine] authority in
            try await engine.excludeSelectedStorageItem(
                authorityId: authority.authorityID,
                reviewId: reviewID,
                nodeId: nodeID
            )
        }
    }

    func listExclusions(grantID: String) async throws -> [FfiStorageExclusion] {
        try await coordinator.withRegisteredAccess(
            grantID: grantID,
            registrar: registrar
        ) { [engine] authority in
            try await engine.listSelectedStorageExclusions(
                authorityId: authority.authorityID
            )
        }
    }

    func revokeExclusion(exclusionID: String) async -> Bool {
        await engine.revokeSelectedStorageExclusion(exclusionId: exclusionID)
    }

    func cleanupSpaceLens(
        grantID: String,
        reviewID: String,
        candidateIDs: [String]
    ) async throws -> FfiStorageCleanupResult {
        let options = FfiCleanupOptions(
            useTrash: true,
            secureDelete: false,
            force: false,
            dryRun: false
        )
        return try await coordinator.withRegisteredAccess(
            grantID: grantID,
            registrar: registrar
        ) { [engine] authority in
            try await engine.cleanupSpaceLensSelection(
                authorityId: authority.authorityID,
                reviewId: reviewID,
                candidateIds: candidateIDs,
                options: options
            )
        }
    }

    func scanLargeFiles(grantID: String, minSizeBytes: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanLargeFilesSelectedRoot(
                authorityId: authority.authorityID,
                minSizeBytes: minSizeBytes,
                maxResults: maxResults,
                cancelToken: cancelToken
            )
        }
    }

    func scanOldFiles(grantID: String, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanOldFilesSelectedRoot(
                authorityId: authority.authorityID,
                minAgeDays: minAgeDays,
                maxResults: maxResults,
                cancelToken: cancelToken
            )
        }
    }

    func scanLargeOldFiles(grantID: String, minSizeBytes: UInt64, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanLargeOldFilesSelectedRoot(
                authorityId: authority.authorityID,
                minSizeBytes: minSizeBytes,
                minAgeDays: minAgeDays,
                maxResults: maxResults,
                cancelToken: cancelToken
            )
        }
    }

    func cleanup(grantID: String, candidateIDs: [String], options: FfiCleanupOptions, feature: FfiFeature) async throws -> FfiCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.cleanupSelectedStorage(
                authorityId: authority.authorityID,
                candidateIds: candidateIDs,
                options: options,
                feature: feature
            )
        }
    }
}

extension SelectedStorageAccessService {
    /// Test doubles that do not model the kept tree: every browse is a walk, every row admitted.
    func browse(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>) {
        analyze(grantID: grantID, sourceReviewID: sourceReviewID, nodeID: nodeID, maxDepth: maxDepth,
                cancelToken: cancelToken)
    }

    func prepareSpaceLensCleanup(grantID: String, reviewID: String,
                                 candidateIDs: [String]) async throws -> FfiStorageCleanupPreparation {
        FfiStorageCleanupPreparation(admittedIds: candidateIDs, refusedIds: [])
    }

    func largeFileThumbnail(grantID: String, candidateID: String, cacheKey: String,
                            pointSize: CGFloat, scale: CGFloat) async -> NSImage? { nil }

    func revealLargeFileFolder(grantID: String, folderID: String) async -> FfiStorageItemActionResult {
        FfiStorageItemActionResult(terminal: .unsupported, reason: .notApplicable)
    }

    /// Compatibility for the existing Space Lens screen until it consumes the
    /// review-aware stream directly. The scoped service still owns stream
    /// termination and all raw-path authority.
    func analyze(
        grantID: String,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult {
        let operation = analyze(
            grantID: grantID,
            sourceReviewID: nil,
            nodeID: nodeID,
            maxDepth: maxDepth,
            cancelToken: cancelToken
        )
        return try await operation.task.value
    }
}
