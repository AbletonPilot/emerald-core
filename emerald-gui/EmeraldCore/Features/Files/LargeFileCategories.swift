import Foundation
@preconcurrency import EmeraldRustFFI

// Ported from Purge `Models/LargeFile.swift` (MIT, © 2026 Jithin Sabu, commit 7ef6695):
// the category table, the row kinds, search matching and the chip fallback. Rows here
// are engine candidates, so the inputs are the display name and the folder labels.

enum LargeFileCategory: String, CaseIterable, Identifiable, Hashable {
    case video
    case audio
    case image
    case pdf
    case archive
    case document
    case aiModel
    case other

    var id: String { rawValue }

    var displayName: String {
        switch self {
        case .video: return String(localized: "largeFiles.category.video")
        case .audio: return String(localized: "largeFiles.category.audio")
        case .image: return String(localized: "largeFiles.category.image")
        case .pdf: return String(localized: "largeFiles.category.pdf")
        case .archive: return String(localized: "largeFiles.category.archive")
        case .document: return String(localized: "largeFiles.category.document")
        case .aiModel: return String(localized: "largeFiles.category.aiModel")
        case .other: return String(localized: "largeFiles.category.other")
        }
    }

    var symbolName: String {
        switch self {
        case .video: return "film"
        case .audio: return "music.note"
        case .image: return "photo"
        case .pdf: return "doc.richtext"
        case .archive: return "archivebox"
        case .document: return "doc.text"
        case .aiModel: return "cpu"
        case .other: return "doc"
        }
    }

    static func category(forFileName name: String) -> LargeFileCategory {
        switch (name as NSString).pathExtension.lowercased() {
        case "mov", "mp4", "m4v", "avi", "mkv", "wmv", "flv", "webm", "mpg", "mpeg", "hevc", "prores":
            return .video
        case "mp3", "wav", "aac", "flac", "m4a", "aiff", "aif", "ogg", "wma":
            return .audio
        case "jpg", "jpeg", "png", "gif", "tiff", "tif", "bmp", "heic", "heif", "raw", "psd", "webp", "svg":
            return .image
        case "pdf":
            return .pdf
        case "zip", "rar", "7z", "tar", "gz", "bz2", "dmg", "pkg", "iso", "xip", "ipsw":
            return .archive
        case "doc", "docx", "pages", "xls", "xlsx", "numbers", "ppt", "pptx", "key", "txt", "rtf", "csv", "epub":
            return .document
        case "gguf", "safetensors", "onnx", "pt", "pth", "ckpt", "tdict", "mlmodelc", "mlpackage":
            return .aiModel
        default:
            return .other
        }
    }
}

/// What a row is when its size alone doesn't say. Purge also labels virtual
/// machines and model stores; the engine steps over those whole instead.
enum LargeFileKind: Hashable {
    case restoreImage
    case unfinishedDownload

    static func kind(forFileName name: String) -> LargeFileKind? {
        let ext = (name as NSString).pathExtension.lowercased()
        if ext == "ipsw" { return .restoreImage }
        if ["crdownload", "part", "prlupd-part"].contains(ext) { return .unfinishedDownload }
        return nil
    }

    var badgeText: String {
        switch self {
        case .restoreImage: return String(localized: "largeFiles.kind.restoreImage")
        case .unfinishedDownload: return String(localized: "largeFiles.kind.unfinishedDownload")
        }
    }

    var explanation: String {
        switch self {
        case .restoreImage: return String(localized: "largeFiles.kind.restoreImage.detail")
        case .unfinishedDownload: return String(localized: "largeFiles.kind.unfinishedDownload.detail")
        }
    }
}

extension FfiLargeFile {
    var category: LargeFileCategory {
        modelSource.isEmpty ? LargeFileCategory.category(forFileName: displayName) : .aiModel
    }
    var kind: LargeFileKind? { LargeFileKind.kind(forFileName: displayName) }

    /// The folder the row shows: the selected folder's label and the folders below it.
    var folderLabel: String {
        relativeLocation.isEmpty ? locationLabel : locationLabel + "/" + relativeLocation
    }

    /// Every whitespace-separated term must appear in the name, the folder or the
    /// kind badge; case- and diacritic-insensitive, so "resume" finds `Résumé.pdf`.
    func matches(searchQuery query: String) -> Bool {
        let terms = query.split(whereSeparator: \.isWhitespace)
        guard !terms.isEmpty else { return true }
        let haystack = [displayName, folderLabel, kind?.badgeText].compactMap { $0 }.joined(separator: "\n")
        return terms.allSatisfy {
            haystack.range(of: $0, options: [.caseInsensitive, .diacriticInsensitive]) != nil
        }
    }
}

enum LargeFileCategoryFilter {
    static let all = "all"

    /// The chip the list filters on: the picked one while it still has rows, All
    /// otherwise, so an emptied chip never leaves a blank list with nothing lit.
    static func activeRawValue(_ rawValue: String, files: [FfiLargeFile]) -> String {
        guard rawValue != all, files.contains(where: { $0.category.rawValue == rawValue }) else { return all }
        return rawValue
    }
}

/// Purge's size menu, plus Any size for Emerald's old-files-only scan.
enum LargeFileSizeOption: Int, CaseIterable, Identifiable {
    case anySize = 0
    case mb5 = 5
    case mb10 = 10
    case mb50 = 50
    case mb100 = 100
    case mb250 = 250
    case mb500 = 500
    case gb1 = 1000  // Finder units: 1 GB = 1,000 MB (1,024 read "1.02 GB")

    var id: Int { rawValue }

    var label: String {
        guard self != .anySize else { return String(localized: "largeFiles.size.any") }
        return String(format: String(localized: "largeFiles.size.over"),
                      LargeOldFilesViewModel.formatSizeThreshold(Double(rawValue)))
    }
}

enum LargeFileAgeOption: Int, CaseIterable, Identifiable {
    case anyTime = 0
    case oneMonth = 30
    case months3 = 90
    case months6 = 180
    case year1 = 365

    var id: Int { rawValue }

    var label: String {
        switch self {
        case .anyTime: return String(localized: "largeFiles.age.any")
        case .oneMonth: return String(localized: "largeFiles.age.month1")
        case .months3: return String(localized: "largeFiles.age.months3")
        case .months6: return String(localized: "largeFiles.age.months6")
        case .year1: return String(localized: "largeFiles.age.year1")
        }
    }
}
