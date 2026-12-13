import XCTest
@testable import MeerkatKit

final class ConversationMarkdownTests: XCTestCase {
    // The header is the paragraph's last line; `\|` stays in the cell and short rows are padded.
    func testTablesTakeAlignmentEscapedPipesAndLineBreaks() {
        XCTAssertEqual(ConversationMarkdownDocument("对比如下：\n| 文件 | 改动 | 行数 |\n|:---|:---:|---:|\n| `a\\|b` | **新增** | 12 |\n| c.swift | 删除<br>重写\n\n结束").blocks, [
            .paragraph("对比如下："),
            .table(.init(header: ["文件", "改动", "行数"], alignments: [.leading, .center, .trailing],
                         rows: [["`a|b`", "**新增**", "12"], ["c.swift", "删除\n重写", ""]])),
            .paragraph("结束")
        ])
    }

    func testStreamingTableStaysTextUntilTheDelimiterRowMatches() {
        XCTAssertEqual(ConversationMarkdownDocument("| a | b |\n|---").blocks, [.paragraph("| a | b |\n|---")])
        XCTAssertEqual(ConversationMarkdownDocument("| a | b |\n|---|---|").blocks,
                       [.table(.init(header: ["a", "b"], alignments: [.leading, .leading], rows: []))])
    }

    func testTableEndsAtAnotherBlockAndKeepsExtraCellsOut() {
        XCTAssertEqual(ConversationMarkdownDocument("a | b\n- | -\n1 | 2 | 3\n- 列表").blocks, [
            .table(.init(header: ["a", "b"], alignments: [.leading, .leading], rows: [["1", "2"]])),
            .listItem("列表", marker: "•", depth: 0)
        ])
    }

    func testTaskItemsContinuationLinesAndCodeInsideLists() {
        let source = "## 计划 ##\n- [x] 已完成\n- [ ] 待办\n  继续说明\n1. 步骤\n\n   补充段落\n   ```bash\n   npm test\n   ```\n- 外层\n    - 内层\n      ```sh\n      ls -a\n      ```"
        XCTAssertEqual(ConversationMarkdownDocument(source).blocks, [
            .heading("计划", level: 2),
            .task("已完成", checked: true, depth: 0), .task("待办\n继续说明", checked: false, depth: 0),
            .listItem("步骤\n\n补充段落", marker: "1.", depth: 0), .code("npm test", language: "bash"),
            .listItem("外层", marker: "•", depth: 0), .listItem("内层", marker: "•", depth: 2),
            .code("ls -a", language: "sh")
        ])
    }

    func testQuotesNestBlocksAndRecognizeAlerts() {
        XCTAssertEqual(ConversationMarkdownDocument("> [!WARNING]\n> 小心\n> > 嵌套\n\n> 普通\n> - 项\n\n> [!note]").blocks, [
            .quote([.paragraph("小心"), .quote([.paragraph("嵌套")], callout: nil)], callout: .warning),
            .quote([.paragraph("普通"), .listItem("项", marker: "•", depth: 0)], callout: nil),
            .quote([], callout: .note)
        ])
    }

    // Same expectations as desktop's `column_widths` tests.
    func testTableColumnsShareTheWidthLikeDesktop() {
        typealias Table = ConversationMarkdownDocument.Table
        XCTAssertEqual(Table.columnWidths([10, 100], width: 300, least: 48), [97, 203])
        XCTAssertEqual(Table.columnWidths([30, 1000, 1000], width: 480, least: 48), [48, 216, 216])
        XCTAssertEqual(Table.columnWidths([30, 1000, 3000], width: 480, least: 48), [48, 108, 324])
        XCTAssertEqual(Table.columnWidths(Array(repeating: 1000, count: 12), width: 480, least: 48), Array(repeating: 40, count: 12))
        XCTAssertEqual(Table.columnWidths([0, 0], width: 0, least: 48), [0, 0])
    }

    func testTablesFitOnlyFromTheWidthThatKeepsEveryColumnReadable() {
        typealias Table = ConversationMarkdownDocument.Table
        // No column is narrower than an even share, so the proportional split leaves the first one at 26 pt.
        XCTAssertEqual(Table.columnWidths([139, 305, 590, 980], width: 385, least: 64).first, 26)
        XCTAssertEqual(Table.fittingWidth([139, 305, 590, 980], least: 64), 556)
        // Readable at 299 pt, but at 300 pt the first column turns whole and squeezes the second to 57 pt.
        XCTAssertEqual(Table.columnWidths([100, 101, 250], width: 300, least: 64), [100, 57, 143])
        XCTAssertEqual(Table.fittingWidth([100, 101, 250], least: 64), 302)
        XCTAssertEqual(Table.fittingWidth([10, 100], least: 64), 128)
        XCTAssertEqual(Table.fittingWidth([], least: 64), 0)
        for natural: [CGFloat] in [[139, 305, 590, 980], [100, 101, 250], [30, 1000, 3000], [64, 64, 64], [70, 90, 400, 400, 1200]] {
            let fitting = Table.fittingWidth(natural, least: 64)
            XCTAssertLessThan(Table.columnWidths(natural, width: fitting - 1, least: 64).min()!, 64, "\(natural)")
            for width in stride(from: fitting, through: natural.reduce(0, +) + 10, by: 1) {
                XCTAssertGreaterThanOrEqual(Table.columnWidths(natural, width: width, least: 64).min()!, 64, "\(natural) at \(width)")
            }
        }
    }

    func testDiffLinesColorAddedRemovedAndHunks() {
        let source = "@@ -1 +1 @@\n-old\n+new\r\n same"
        let tokens = CodeSyntax.tokens(source, language: "patch")
        XCTAssertEqual(tokens.map(\.text).joined(), source)
        XCTAssertEqual(tokens.filter { $0.kind == .keyword }.map(\.text), ["@@ -1 +1 @@"])
        XCTAssertEqual(tokens.filter { $0.kind == .removed }.map(\.text), ["-old"])
        XCTAssertEqual(tokens.filter { $0.kind == .added }.map(\.text), ["+new"])
    }

    func testCallsAndMacrosColorAsFunctionsAndCapitalizedNamesAsTypes() {
        let rust = CodeSyntax.tokens("fn f(s: &'a str) -> URL { println!(\"{}\", 'x'); Vec::new() }", language: "rust,ignore")
        XCTAssertEqual(rust.filter { $0.kind == .function }.map(\.text), ["f", "println!", "new"])
        XCTAssertEqual(rust.filter { $0.kind == .type }.map(\.text), ["Vec"])
        XCTAssertEqual(rust.filter { $0.kind == .string }.map(\.text), ["\"{}\"", "'x'"])
        let swift = CodeSyntax.tokens("guard let view = makeView() else { return }", language: "swift")
        XCTAssertEqual(swift.filter { $0.kind == .keyword }.map(\.text), ["guard", "let", "else", "return"])
        XCTAssertEqual(swift.filter { $0.kind == .function }.map(\.text), ["makeView"])
    }

    func testDesktopLanguagesAndAliases() {
        XCTAssertEqual(CodeSyntax.tokens("def run(): pass", language: "python3").filter { $0.kind == .keyword }.map(\.text), ["def", "pass"])
        XCTAssertEqual(CodeSyntax.tokens("func main() {}", language: "golang").filter { $0.kind == .keyword }.map(\.text), ["func"])
        XCTAssertEqual(CodeSyntax.tokens("{\"a\": true} // c", language: "jsonc").filter { $0.kind == .comment }.map(\.text), ["// c"])
        XCTAssertEqual(CodeSyntax.tokens("let a: A = 1", language: "ts:src/a.ts").filter { $0.kind == .keyword }.map(\.text), ["let"])
        XCTAssertEqual(CodeSyntax.tokens("from swift\nRUN make # build", language: "Dockerfile").filter { $0.kind == .keyword }.map(\.text), ["from", "RUN"])
        XCTAssertEqual(CodeSyntax.tokens("[a]\nkey = \"v\" ; note", language: "ini").filter { $0.kind == .comment }.map(\.text), ["; note"])
        XCTAssertEqual(CodeSyntax.tokens("local x = 1 --[[ block ]] -- line", language: "lua").filter { $0.kind == .comment }.map(\.text), ["--[[ block ]]", "-- line"])
        XCTAssertEqual(CodeSyntax.tokens("echo a#b # note", language: "zsh").filter { $0.kind == .comment }.map(\.text), ["# note"])
        let html = CodeSyntax.tokens("<div class=\"a\">it's</div><!-- x -->", language: "vue")
        XCTAssertEqual(html.filter { $0.kind == .keyword }.map(\.text), ["div", "div"])
        XCTAssertEqual(html.filter { $0.kind == .string }.map(\.text), ["\"a\""])
        XCTAssertEqual(html.filter { $0.kind == .comment }.map(\.text), ["<!-- x -->"])
        let source = "plain *text* 1"
        XCTAssertEqual(CodeSyntax.tokens(source, language: "markdown"), [.init(text: source, kind: .plain)])
    }

    func testLongCodeFoldsToTwelveLinesOrAKilobyte() {
        let lines = (1...25).map(String.init).joined(separator: "\n")
        let folded = FoldedText(lines, foldAt: 20, maxBytes: 2048, open: false)
        XCTAssertEqual(folded.lines, 25)
        XCTAssertTrue(folded.long)
        XCTAssertEqual(folded.shown, (1...12).map(String.init).joined(separator: "\n"))
        XCTAssertEqual(FoldedText(lines, foldAt: 20, maxBytes: 2048, open: true).shown, lines)
        XCTAssertFalse(FoldedText("a\nb\n", foldAt: 20, maxBytes: 2048, open: false).long)
        XCTAssertEqual(FoldedText("a\nb\n", foldAt: 20, maxBytes: 2048, open: false).lines, 2)
        let wide = FoldedText(String(repeating: "中", count: 3000), foldAt: 20, maxBytes: 2048, open: false)
        XCTAssertTrue(wide.long)
        XCTAssertEqual(wide.lines, 1)
        XCTAssertEqual(wide.shown, String(repeating: "中", count: 341))
    }
}
