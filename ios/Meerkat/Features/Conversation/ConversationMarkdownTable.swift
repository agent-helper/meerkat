import MeerkatKit
import SwiftUI

/// Columns share the reply width by content, as on desktop. When that split would leave any column
/// below a readable minimum, the table keeps natural widths and scrolls inside the reply instead.
struct ConversationMarkdownTable: View {
    let table: ConversationMarkdownDocument.Table
    @ScaledMetric(relativeTo: .subheadline) private var leastColumn: CGFloat = 64
    @ScaledMetric(relativeTo: .subheadline) private var widestScrollingColumn: CGFloat = 240

    private var columns: Int { table.header.count }
    private static let line = Color.primary.opacity(0.12)

    var body: some View {
        ViewThatFits(in: .horizontal) {
            grid(fitting: true)
            ScrollView(.horizontal) { grid(fitting: false) }
        }
        .overlay(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code).strokeBorder(Self.line))
        .clipShape(RoundedRectangle(cornerRadius: InterfaceStyle.Radius.code))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("表格")
    }

    private func grid(fitting: Bool) -> some View {
        MarkdownTableLayout(columns: columns, fitting: fitting, least: leastColumn, widest: widestScrollingColumn) {
            ForEach(0...table.rows.count, id: \.self) { row in
                ForEach(0..<columns, id: \.self) { column in
                    cell(row: row, column: column)
                }
            }
        }
    }

    private func cell(row: Int, column: Int) -> some View {
        let header = row == 0
        let text = ConversationMarkdown.inline(header ? table.header[column] : table.rows[row - 1][column],
                                               code: .system(.subheadline, design: .monospaced))
        let alignment = table.alignments[column]
        return Text(text)
            .font(header ? .subheadline.weight(.semibold) : .subheadline)
            .multilineTextAlignment(alignment.text)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 10).padding(.vertical, 8)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: alignment.frame)
            .background(header ? InterfaceStyle.contentSurface : .clear)
            .overlay(alignment: .bottom) { if row < table.rows.count { Self.line.frame(height: 1) } }
            .overlay(alignment: .trailing) { if column < columns - 1 { Self.line.frame(width: 1) } }
            // Body cells read with their column name, since VoiceOver moves cell by cell.
            .accessibilityLabel(header ? Text(text) : Text(String(ConversationMarkdown.inline(table.header[column]).characters) + "：") + Text(text))
    }
}

/// Cells arrive row by row; each row is as tall as its tallest cell.
private struct MarkdownTableLayout: Layout {
    let columns: Int
    /// Shares the proposed width; otherwise columns keep their natural widths for scrolling.
    let fitting: Bool
    let least: CGFloat
    let widest: CGFloat

    /// Each column's unwrapped width, measured once per change of cells.
    func makeCache(subviews: Subviews) -> [CGFloat] {
        var natural = Array(repeating: CGFloat.zero, count: columns)
        for (index, subview) in subviews.enumerated() {
            natural[index % columns] = max(natural[index % columns], subview.sizeThatFits(.unspecified).width.rounded(.up))
        }
        return natural
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGFloat]) -> CGSize {
        let widths = columnWidths(proposal.width, natural: cache)
        return CGSize(width: widths.reduce(0, +), height: rowHeights(widths, subviews).reduce(0, +))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGFloat]) {
        let widths = columnWidths(bounds.width, natural: cache)
        var y = bounds.minY
        for (row, height) in rowHeights(widths, subviews).enumerated() {
            var x = bounds.minX
            for column in 0..<columns {
                subviews[row * columns + column].place(at: CGPoint(x: x, y: y), anchor: .topLeading,
                                                       proposal: ProposedViewSize(width: widths[column], height: height))
                x += widths[column]
            }
            y += height
        }
    }

    private func columnWidths(_ width: CGFloat?, natural: [CGFloat]) -> [CGFloat] {
        guard fitting else { return natural.map { min(max($0, least), widest) } }
        // Unproposed, the table asks for the width that keeps every column readable, so `ViewThatFits` scrolls narrower.
        let available = width.flatMap { $0.isFinite ? $0 : nil }
            ?? ConversationMarkdownDocument.Table.fittingWidth(natural, least: least)
        return ConversationMarkdownDocument.Table.columnWidths(natural, width: available, least: least)
    }

    private func rowHeights(_ widths: [CGFloat], _ subviews: Subviews) -> [CGFloat] {
        stride(from: 0, to: subviews.count, by: columns).map { start in
            (0..<columns).map { subviews[start + $0].sizeThatFits(ProposedViewSize(width: widths[$0], height: nil)).height }.max() ?? 0
        }
    }
}

private extension ConversationMarkdownDocument.Table.Alignment {
    var text: TextAlignment {
        switch self {
        case .leading: .leading
        case .center: .center
        case .trailing: .trailing
        }
    }

    var frame: SwiftUI.Alignment {
        switch self {
        case .leading: .topLeading
        case .center: .top
        case .trailing: .topTrailing
        }
    }
}
