import SwiftUI
import UniformTypeIdentifiers

/// Minimal `FileDocument` wrapper around exported text so SwiftUI's
/// `.fileExporter` can write CSV / JSON without a hand-rolled writer.
struct TextFileDocument: FileDocument {
    static var readableContentTypes: [UTType] { [.commaSeparatedText, .json] }

    var text: String

    init(text: String) { self.text = text }

    init(configuration: ReadConfiguration) throws {
        if let data = configuration.file.regularFileContents {
            text = String(decoding: data, as: UTF8.self)
        } else {
            text = ""
        }
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}

/// Reusable "Export" menu (CSV / JSON) that serializes a lazily-produced
/// ``ExportTable`` and saves it through the native file exporter. Disabled when
/// there is nothing to export.
///
/// The table is produced via `makeTable` only when a format is actually picked,
/// so building it never runs on a plain re-render; `isEmpty` is the cheap flag
/// the caller already knows for the disabled state.
struct ExportButton: View {
    /// Suggested filename without extension, e.g. "duplicates".
    let filenameStem: String
    /// Whether there is anything to export (drives the disabled state).
    let isEmpty: Bool
    /// Builds the table on demand at export time.
    let makeTable: () -> ExportTable

    @State private var document = TextFileDocument(text: "")
    @State private var format: ExportFormat = .csv
    @State private var isExporting = false
    @State private var exportError: String?

    var body: some View {
        Menu {
            ForEach(ExportFormat.allCases) { fmt in
                Button(fmt.displayName) { begin(fmt) }
            }
        } label: {
            Label(String(localized: "export.button"), systemImage: "square.and.arrow.up")
        }
        .menuStyle(.borderlessButton)
        .secondaryButtonLabel()
        .fixedSize()
        .disabled(isEmpty)
        .fileExporter(
            isPresented: $isExporting,
            document: document,
            contentType: format.contentType,
            defaultFilename: "\(filenameStem).\(format.fileExtension)"
        ) { result in
            // A successful save is self-evident (the user chose the location);
            // surface only failures so a disk/permission error isn't swallowed.
            if case .failure(let error) = result {
                exportError = error.emeraldUserMessage
            }
        }
        .alert(
            String(localized: "export.error.title"),
            isPresented: Binding(get: { exportError != nil }, set: { if !$0 { exportError = nil } })
        ) {
            Button(String(localized: "common.ok"), role: .cancel) { exportError = nil }
        } message: {
            Text(exportError ?? "")
        }
    }

    private func begin(_ fmt: ExportFormat) {
        format = fmt
        document = TextFileDocument(text: ResultExporter.serialize(makeTable(), as: fmt))
        isExporting = true
    }
}
