import XCTest
@testable import MeerkatKit

final class ReplyTranslationTests: XCTestCase {
    private func kept(_ text: AttributedString) -> [String] {
        text.runs[KeepOriginalAttribute.self].compactMap { value, range in value == true ? String(text[range].characters) : nil }
    }
    private func blocks(_ markdown: String) -> [ConversationMarkdownDocument.Block] { ConversationMarkdownDocument(markdown).blocks }

    func testSegmentsSkipCodeAndWalkQuotesAndTables() {
        let walk = #"# 标题\#n\#n段落 `a.b()`\#n\#n```swift\#nlet x = 1\#n```\#n\#n> - 引用项\#n\#n| 列 |\#n|---|\#n| 格 |"#
        let segments = ReplyTranslation(walk).segments
        XCTAssertEqual(segments.map(\.id), ["0", "1", "2", "3", "4"])
        XCTAssertEqual(segments.map { String($0.text.characters) }, ["标题", "段落 a.b()", "引用项", "列", "格"])
        XCTAssertEqual(kept(segments[1].text), ["a.b()"])
    }

    func testPathsFilesAndURLsAreKept() {
        let text = "改了 ConversationComponents.swift 和 /abs/path:200，见 docs/design. 也看 ~/.claude/settings.json、C:\\Users\\me 与 https://example.com/a?b=1 还有 www.apple.com"
        XCTAssertEqual(kept(ReplyTranslation(text).segments[0].text), [
            "ConversationComponents.swift", "/abs/path:200", "docs/design", "~/.claude/settings.json", "C:\\Users\\me",
            "https://example.com/a?b=1", "www.apple.com",
        ])
        XCTAssertEqual(kept(ReplyTranslation("hello 完成。 end. 3.5").segments[0].text), [])
        XCTAssertEqual(kept(ReplyTranslation("修改了ConversationComponents.swift文件").segments[0].text), ["ConversationComponents.swift"])
    }

    // Traditional models return plain text, so a link survives only on text the translator leaves alone.
    func testLinkTextIsKept() {
        XCTAssertEqual(kept(ReplyTranslation("见 [ConversationComponents.swift](/abs/a.swift:200)").segments[0].text),
                       ["ConversationComponents.swift"])
        XCTAssertEqual(kept(ReplyTranslation("See [the notes](https://a.com) first").segments[0].text), ["the notes"])
        XCTAssertTrue(ReplyTranslation("[ConversationComponents.swift](/abs/a.swift:200)").segments.isEmpty)
    }

    // Seen on an iPhone 13 (traditional model, plain text back): the translator capitalized the skipped code.
    func testKeptTextComesBackWhenThePlainTranslationChangedItsCase() {
        let source = "`swift test` is picking up the Command Line Tools, which lack XCTest."
        let output = ReplyTranslation(source).markdown(translated: ["0": AttributedString("Swift test正在接收缺少XCTest的命令行工具。")])
        XCTAssertEqual(blocks(output), [.paragraph("`swift test`正在接收缺少XCTest的命令行工具。")], output)
    }

    func testLinksComeBackOnTheirKeptText() {
        let output = ReplyTranslation("Read [the notes](https://a.com) and a.swift")
            .markdown(translated: ["0": AttributedString("阅读 the notes 和 a.swift")])
        XCTAssertEqual(blocks(output), [.paragraph("阅读 [the notes](https://a.com) 和 a.swift")], output)
    }

    func testDetectableTextLeavesKeptRunsOut() {
        let detectable = ReplyTranslation(#"运行 `swift test` 后看 a.swift"#).detectableText
        XCTAssertTrue(detectable.contains("运行") && detectable.contains("后看"), detectable)
        XCTAssertFalse(detectable.contains("swift test") || detectable.contains("a.swift"), detectable)
    }

    func testRebuildUsesTranslationsAndKeepsStructure() {
        let reply = ReplyTranslation(#"- **Bold** item `x`\#n- second"#)
        let output = reply.markdown(translated: ["0": InlineMarkdown.parse(#"**加粗** 项目 `x`"#), "1": InlineMarkdown.parse("第二")])
        XCTAssertEqual(blocks(output), blocks(#"- **加粗** 项目 `x`\#n\#n- 第二"#), output)
    }

    func testTranslationThatLostKeptTextFallsBackToOriginal() {
        let source = #"运行 `swift test`"#
        XCTAssertEqual(blocks(ReplyTranslation(source).markdown(translated: ["0": AttributedString("Run swift")])), blocks(source))
    }

    func testTranslationThatLostALinkFallsBackToOriginal() {
        let source = "看[说明](https://a.com)的内容"
        XCTAssertEqual(blocks(ReplyTranslation(source).markdown(translated: ["0": AttributedString("See the notes")])), blocks(source))
    }

    func testTranslationThatLostFormattingIsStillUsed() {
        let output = ReplyTranslation("**Bold** words").markdown(translated: ["0": AttributedString("加粗的词")])
        XCTAssertEqual(blocks(output), [.paragraph("加粗的词")])
    }

    // The system may return a skipped run as plain text; its code formatting comes back from the source.
    func testCodeRunsKeepTheirFormattingWhenTheTranslatorDropsIt() {
        let output = ReplyTranslation(#"Run `swift test` now"#).markdown(translated: ["0": AttributedString("现在运行 swift test")])
        XCTAssertEqual(blocks(output), [.paragraph(#"现在运行 `swift test`"#)])
    }

    // One request the translator finds empty fails the whole batch, so text without letters is never sent.
    func testOnlyTextWithLettersOutsideKeptRunsIsSent() {
        let punctuated = ReplyTranslation(#"`a.swift`, `b.swift` → `c.swift`"#)
        XCTAssertTrue(punctuated.segments.isEmpty)
        XCTAssertTrue(punctuated.detectableText.isEmpty)
        let table = ReplyTranslation("| 文件 | 行数 |\n|---|---|\n| a.swift | 12 |\n| docs/design.md | 新增 |")
        XCTAssertEqual(table.segments.map { String($0.text.characters) }, ["文件", "行数", "新增"])
        let output = table.markdown(translated: ["0": AttributedString("File"), "1": AttributedString("Lines"), "2": AttributedString("Added")])
        XCTAssertEqual(blocks(output), blocks("| File | Lines |\n|---|---|\n| a.swift | 12 |\n| docs/design.md | Added |"), output)
    }

    // Restored code lands on a whole word, never inside one, and every dropped run comes back.
    func testRestoredCodeTakesWholeWordsAndEveryRun() {
        let inWord = ReplyTranslation(#"我改了 `id` 字段"#).markdown(translated: ["0": AttributedString("I did change the id field")])
        XCTAssertEqual(blocks(inWord), [.paragraph(#"I did change the `id` field"#)])
        let twice = ReplyTranslation(#"`x` 和 `x` 都改了"#).markdown(translated: ["0": AttributedString("x and x both changed")])
        XCTAssertEqual(blocks(twice), [.paragraph(#"`x` and `x` both changed"#)])
    }

    func testCodeOnlyReplyHasNoSegments() {
        let codeOnly = ReplyTranslation("```sh\nls\n```")
        XCTAssertTrue(codeOnly.segments.isEmpty)
        XCTAssertTrue(codeOnly.detectableText.isEmpty)
        XCTAssertTrue(ReplyTranslation(#"`only code`"#).detectableText.isEmpty)
    }
}
