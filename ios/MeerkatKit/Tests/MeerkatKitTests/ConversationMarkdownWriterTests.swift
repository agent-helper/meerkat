import XCTest
@testable import MeerkatKit

final class ConversationMarkdownWriterTests: XCTestCase {
    private func assertRoundTrips(_ source: String, file: StaticString = #filePath, line: UInt = #line) {
        let blocks = ConversationMarkdownDocument(source).blocks
        let written = ConversationMarkdownDocument.markdown(blocks)
        XCTAssertEqual(ConversationMarkdownDocument(written).blocks, blocks, written, file: file, line: line)
    }

    // Sources of the parser's own tests, plus every heading level and a divider.
    func testRoundTripsEveryBlockKind() {
        assertRoundTrips("对比如下：\n| 文件 | 改动 | 行数 |\n|:---|:---:|---:|\n| `a\\|b` | **新增** | 12 |\n| c.swift | 删除<br>重写\n\n结束")
        assertRoundTrips("a | b\n- | -\n1 | 2 | 3\n- 列表")
        assertRoundTrips("## 计划 ##\n- [x] 已完成\n- [ ] 待办\n  继续说明\n1. 步骤\n\n   补充段落\n   ```bash\n   npm test\n   ```\n- 外层\n    - 内层\n      ```sh\n      ls -a\n      ```")
        assertRoundTrips("> [!WARNING]\n> 小心\n> > 嵌套\n\n> 普通\n> - 项\n\n> [!note]")
        assertRoundTrips("# 一\n\n---\n\n###### 六")
    }

    func testRoundTripsTables() {
        let table = ConversationMarkdownDocument.Block.table(.init(
            header: ["文件", "说明"], alignments: [.center, .trailing], rows: [["a|b", "删除\n重写"]]))
        let written = ConversationMarkdownDocument.markdown([table])
        XCTAssertEqual(ConversationMarkdownDocument(written).blocks, [table])
        XCTAssertTrue(written.contains(#"a\|b"#), written)
        XCTAssertTrue(written.contains("删除<br>重写"), written)
    }

    func testCodeFenceOutgrowsBackticksInside() {
        let fenced = ConversationMarkdownDocument.Block.code("```\nx\n```", language: "md")
        XCTAssertEqual(ConversationMarkdownDocument(ConversationMarkdownDocument.markdown([fenced])).blocks, [fenced])
    }

    func testInlineRoundTrip() {
        let inline = #"普通 **加粗** *斜体* ~~删除~~ `code` [链接](https://a.com) 和 [**粗链接**](https://b.com)"#
        let parsed = InlineMarkdown.parse(inline)
        XCTAssertEqual(InlineMarkdown.parse(InlineMarkdown.markdown(parsed)), parsed, InlineMarkdown.markdown(parsed))
    }

    // CommonMark won't close `**` after punctuation when a letter follows, so edge punctuation moves outside.
    func testEmphasisNextToCJKPunctuationStillParses() {
        func styled(_ text: String, _ intent: InlinePresentationIntent? = nil) -> AttributedString {
            var styled = AttributedString(text)
            styled.inlinePresentationIntent = intent
            return styled
        }
        func runs(_ intent: InlinePresentationIntent, in text: AttributedString) -> [String] {
            text.runs.filter { $0.inlinePresentationIntent?.contains(intent) == true }.map { String(text[$0.range].characters) }
        }
        let cases: [(AttributedString, InlinePresentationIntent, String)] = [
            (styled("注意：", .stronglyEmphasized) + styled("运行测试。"), .stronglyEmphasized, "注意"),
            (styled("这是") + styled("「重要」", .stronglyEmphasized) + styled("的事"), .stronglyEmphasized, "重要"),
            (styled("参数") + styled("（可选）", .emphasized) + styled("说明"), .emphasized, "可选"),
            (styled("旧的。", .strikethrough) + styled("新的"), .strikethrough, "旧的"),
        ]
        for (text, intent, styledText) in cases {
            let written = InlineMarkdown.markdown(text)
            let parsed = InlineMarkdown.parse(written)
            XCTAssertEqual(String(parsed.characters), String(text.characters), written)
            XCTAssertEqual(runs(intent, in: parsed), [styledText], written)
        }
    }

    // A translated line may happen to start like a list, heading, quote or divider; it stays text.
    func testLinesThatLookLikeBlocksStayText() {
        let text = AttributedString("第一行\n1. 不是列表\n2) 也不是\n- 也不是\n+ 也不是\n# 不是标题\n> 不是引用\n---")
        let written = InlineMarkdown.markdown(text)
        XCTAssertEqual(ConversationMarkdownDocument(written).blocks.count, 1, written)
        XCTAssertEqual(InlineMarkdown.parse(written), text, written)
    }

    func testPlainTextEscapesMarkdownCharacters() {
        let plain = #"价格 *2* 和 [注] `x` ~y~"#
        let written = InlineMarkdown.markdown(AttributedString(plain))
        XCTAssertEqual(InlineMarkdown.parse(written), AttributedString(plain), written)
        XCTAssertEqual(InlineMarkdown.markdown(AttributedString("snake_case/file.py")), "snake_case/file.py")
    }
}
