import Foundation

/// Long text shown as a prefix until expanded, cut by desktop's `folded_text` rules.
public struct FoldedText: Equatable, Sendable {
    /// All of the source, or its first `shownLines` lines while folded.
    public let shown: String
    public let lines: Int
    /// Long enough to fold, so it gets a toggle.
    public let long: Bool

    /// Folds past `foldAt` lines or `maxBytes`; the latter also cuts the folded view to `shownBytes`.
    public init(_ source: String, foldAt: Int, maxBytes: Int, shownLines: Int = 12, shownBytes: Int = 1024, open: Bool) {
        let bytes = Array(source.utf8)
        let newline = UInt8(ascii: "\n")
        let breaks = bytes.indices.filter { bytes[$0] == newline }
        lines = breaks.count + (bytes.last.map { $0 == newline ? 0 : 1 } ?? 0)
        let big = bytes.count > maxBytes
        long = lines > foldAt || big
        var end = bytes.count
        if long && !open {
            if breaks.count >= shownLines { end = breaks[shownLines - 1] }
            if big {
                end = min(end, shownBytes)
                // Back off continuation bytes so the cut never splits a scalar.
                while end > 0, end < bytes.count, bytes[end] & 0xC0 == 0x80 { end -= 1 }
            }
        }
        shown = end == bytes.count ? source : String(decoding: bytes[..<end], as: UTF8.self)
    }
}
