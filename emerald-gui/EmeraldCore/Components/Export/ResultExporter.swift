import Foundation
import UniformTypeIdentifiers

/// Output formats a scan result can be exported to.
enum ExportFormat: String, CaseIterable, Identifiable {
    case csv
    case json

    var id: String { rawValue }
    var fileExtension: String { rawValue }
    var displayName: String { self == .csv ? "CSV" : "JSON" }
    var contentType: UTType { self == .csv ? .commaSeparatedText : .json }
}

/// A simple tabular view of a scan result, ready to serialize. Every row is
/// expected to have the same number of cells as `headers`.
struct ExportTable: Equatable {
    let headers: [String]
    let rows: [[String]]

    var isEmpty: Bool { rows.isEmpty }
}

/// Serializes an ``ExportTable`` to CSV or JSON. Pure and dependency-free so
/// the escaping rules are unit-testable without a file system or any UI.
enum ResultExporter {

    static func serialize(_ table: ExportTable, as format: ExportFormat) -> String {
        switch format {
        case .csv: return csv(table)
        case .json: return json(table)
        }
    }

    // MARK: - CSV

    static func csv(_ table: ExportTable) -> String {
        var lines: [String] = [table.headers.map(escapeCSV).joined(separator: ",")]
        for row in table.rows {
            lines.append(row.map(escapeCSV).joined(separator: ","))
        }
        // \n is accepted everywhere we target (Excel/Numbers included) and keeps
        // the output diff-friendly.
        return lines.joined(separator: "\n")
    }

    /// RFC 4180 field escaping: wrap in double quotes when the value contains a
    /// comma, quote, CR or LF, and double any embedded quotes.
    ///
    /// Detection runs over `unicodeScalars`, not `Character`s: Swift fuses a
    /// CR+LF pair into a single grapheme cluster, so a `Character`-level check
    /// for `\r`/`\n` would miss Windows line endings and emit them unquoted.
    private static func escapeCSV(_ field: String) -> String {
        let needsQuoting = field.unicodeScalars.contains { scalar in
            scalar == "," || scalar == "\"" || scalar == "\n" || scalar == "\r"
        }
        guard needsQuoting else { return field }
        return "\"" + field.replacingOccurrences(of: "\"", with: "\"\"") + "\""
    }

    // MARK: - JSON

    /// Array of `{header: cell}` objects. Keys are sorted for deterministic
    /// output; slashes are left unescaped so paths stay readable.
    static func json(_ table: ExportTable) -> String {
        // Pretty-printing an empty array yields "[\n\n]"; emit a clean "[]".
        guard !table.rows.isEmpty else { return "[]" }
        let objects: [[String: String]] = table.rows.map { row in
            var object: [String: String] = [:]
            for (index, header) in table.headers.enumerated() where index < row.count {
                object[header] = row[index]
            }
            return object
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(objects),
              let string = String(data: data, encoding: .utf8) else {
            return "[]"
        }
        return string
    }
}
