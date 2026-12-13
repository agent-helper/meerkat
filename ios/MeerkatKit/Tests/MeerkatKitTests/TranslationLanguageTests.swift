import XCTest
@testable import MeerkatKit

final class TranslationLanguageTests: XCTestCase {
    private func language(_ text: String) -> String? {
        TranslationLanguage.dominant(in: text).map {
            [$0.languageCode?.identifier, $0.script?.identifier].compactMap { $0 }.joined(separator: "-")
        }
    }

    // Plain NLLanguageRecognizer reads the first one as French and the third as English.
    func testMixedRepliesDetectByTheirProse() {
        XCTAssertEqual(language("我修改了 ConversationComponents 里的 reply 按钮，然后重新编译了"), "zh-Hans")
        XCTAssertEqual(language("改好了： 加了 iconOnly 参数，ViewThatFits 去掉了。"), "zh-Hans")
        XCTAssertEqual(language("修好了 parser 里的 bug，现在 build 和 test 都过了。"), "zh-Hans")
        XCTAssertEqual(language("Fixed the bug in 解析器 module.")?.prefix(2), "en")
        XCTAssertEqual(language("Done. I renamed the buttons and ran the tests; all 259 passed.")?.prefix(2), "en")
        XCTAssertEqual(language("ファイルを修正して、テストを実行しました。")?.prefix(2), "ja")
        XCTAssertEqual(language("빌드가 성공했습니다.")?.prefix(2), "ko")
        XCTAssertEqual(language("Ich habe die Datei geändert und die Tests ausgeführt.")?.prefix(2), "de")
    }

    func testTooShortOrIdentifierOnlyIsUndetermined() {
        XCTAssertNil(TranslationLanguage.dominant(in: ""))
        XCTAssertNil(TranslationLanguage.dominant(in: "OK"))
        XCTAssertNil(TranslationLanguage.dominant(in: "ViewThatFits"))
    }

    func testMatchesComparesLanguageAndScript() {
        let language = Locale.Language.init(identifier:)
        XCTAssertTrue(TranslationLanguage.matches(language("en-GB"), language("en-US")))
        XCTAssertTrue(TranslationLanguage.matches(language("zh"), language("zh-Hans")))
        XCTAssertFalse(TranslationLanguage.matches(language("zh-Hans"), language("zh-Hant")))
    }

    // Short Chinese is often the same in both scripts, and the recognizer then picks one by a near coin flip.
    func testChineseThatReadsTheSameInBothScriptsIsAlreadyEither() {
        let hans = Locale.Language(identifier: "zh-Hans"), hant = Locale.Language(identifier: "zh-Hant")
        for text in ["好的", "已完成。"] {
            XCTAssertTrue(TranslationLanguage.isAlready(text, detected: hant, target: hans), text)
            XCTAssertTrue(TranslationLanguage.isAlready(text, detected: hans, target: hant), text)
        }
        XCTAssertFalse(TranslationLanguage.isAlready("已修复", detected: hans, target: hant))
        XCTAssertFalse(TranslationLanguage.isAlready("我已經修好了這個問題", detected: hant, target: hans))
        XCTAssertTrue(TranslationLanguage.isAlready("Done.", detected: Locale.Language(identifier: "en-GB"),
                                                    target: Locale.Language(identifier: "en-US")))
        XCTAssertFalse(TranslationLanguage.isAlready("Done.", detected: Locale.Language(identifier: "en"), target: hans))
    }

    // The app bundle is not localized, so names come from a fixed Chinese locale rather than Locale.current.
    func testNamesAndOrderAreChinese() {
        let language = Locale.Language.init(identifier:)
        XCTAssertEqual(["zh-Hans-CN", "zh-Hant-TW", "en-Latn-US", "en-Latn-GB", "ja-Jpan-JP"].map { TranslationLanguage.name(language($0)) },
                       ["简体中文", "繁体中文", "英语", "英语（英国）", "日语"])
        XCTAssertEqual(TranslationLanguage.byName(["en-US", "ja", "zh-Hans"].map(language)).map(TranslationLanguage.name),
                       ["简体中文", "日语", "英语"])
    }

    func testTargetFollowsSystemAndStoredChoice() {
        let supported = ["en-US", "en-GB", "zh-Hans", "zh-Hant", "ja"].map(Locale.Language.init(identifier:))
        func target(_ stored: String, _ preferred: String, _ supported: [Locale.Language] = supported) -> String? {
            TranslationLanguage.target(stored: stored, preferred: [preferred], supported: supported)?.maximalIdentifier
        }
        XCTAssertEqual(target("", "zh-Hans-CN"), "zh-Hans-CN")
        XCTAssertEqual(target("", "zh-Hant-TW"), "zh-Hant-TW")
        XCTAssertEqual(target("", "en-GB"), "en-Latn-GB")
        XCTAssertEqual(target("", "en-CN"), "en-Latn-US")
        XCTAssertEqual(target("", "sw-KE"), "en-Latn-US")
        XCTAssertEqual(target("ja", "zh-Hans-CN"), "ja-Jpan-JP")
        XCTAssertEqual(target("xx", "zh-Hans-CN"), "zh-Hans-CN")
        XCTAssertNil(target("", "zh-Hans-CN", []))
    }
}
