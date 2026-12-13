import Foundation
import NaturalLanguage

/// Which language a reply is in, and which language it is translated into.
public enum TranslationLanguage {
    /// Replies mix prose with code names; read as is, Chinese with a few identifiers comes out as French or English.
    /// Identifiers go first, and text that is mostly CJK is read for CJK languages only. Nil when unsure.
    public static func dominant(in text: String) -> Locale.Language? {
        let prose = identifier.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: " ")
        let cjk = prose.unicodeScalars.filter { scalar in cjkRanges.contains { $0.contains(scalar.value) } }.count
        let words = prose.split { !($0.isASCII && $0.isLetter) }.count
        let recognizer = NLLanguageRecognizer()
        if cjk > 0, cjk >= words {
            recognizer.languageConstraints = [.simplifiedChinese, .traditionalChinese, .japanese, .korean]
            recognizer.processString(String(String.UnicodeScalarView(prose.unicodeScalars.filter {
                !($0.isASCII && CharacterSet.letters.contains($0))
            })))
        } else {
            recognizer.processString(prose)
        }
        let hypotheses = recognizer.languageHypotheses(withMaximum: 5).map { (Locale.Language(identifier: $0.key.rawValue), $0.value) }
        var byCode: [String: Double] = [:]
        for (language, probability) in hypotheses { byCode[language.languageCode?.identifier ?? "", default: 0] += probability }
        guard let (code, total) = byCode.max(by: { $0.value < $1.value }), total >= 0.6 else { return nil }
        return hypotheses.filter { $0.0.languageCode?.identifier == code }.max { $0.1 < $1.1 }?.0
    }

    /// Same language in the same script: `en-GB` matches `en-US`, `zh-Hans` doesn't match `zh-Hant`.
    public static func matches(_ language: Locale.Language, _ other: Locale.Language) -> Bool {
        let language = Locale.Language(identifier: language.maximalIdentifier)
        let other = Locale.Language(identifier: other.maximalIdentifier)
        return language.languageCode == other.languageCode && language.script == other.script
    }

    /// Whether text detected as `detected` already reads as `target`. Chinese that converts to the target's
    /// script unchanged counts as that script, whichever one the recognizer guessed.
    public static func isAlready(_ text: String, detected: Locale.Language, target: Locale.Language) -> Bool {
        if matches(detected, target) { return true }
        guard detected.languageCode?.identifier == "zh", target.languageCode?.identifier == "zh" else { return false }
        let toTarget = Locale.Language(identifier: target.maximalIdentifier).script?.identifier == "Hant" ? "Hans-Hant" : "Hant-Hans"
        return text.applyingTransform(StringTransform(toTarget), reverse: false) == text
    }

    /// The stored choice while it is supported, else the first preferred language, else English. Nil when nothing is.
    public static func target(stored: String, preferred: [String], supported: [Locale.Language]) -> Locale.Language? {
        guard !supported.isEmpty else { return nil }
        if !stored.isEmpty {
            let chosen = Locale.Language(identifier: stored).maximalIdentifier
            if let language = supported.first(where: { $0.maximalIdentifier == chosen }) { return language }
        }
        if let system = preferred.first.map(Locale.Language.init(identifier:)) {
            let region = Locale.Language(identifier: system.maximalIdentifier).region
            let candidates = supported.filter { matches($0, system) }
            if let language = candidates.first(where: { Locale.Language(identifier: $0.maximalIdentifier).region == region })
                ?? candidates.first { return language }
        }
        return supported.first { $0.maximalIdentifier == "en-Latn-US" }
            ?? supported.first { $0.languageCode?.identifier == "en" }
            ?? supported.first
    }

    /// The interface is Chinese only and the bundle has no localizations, so `Locale.current` would name languages in English.
    private static let interface = Locale(identifier: "zh-Hans")

    /// Chinese is named by script (简体中文), the rest by their shortest identifier (英语, 英语（英国）).
    public static func name(_ language: Locale.Language) -> String {
        let identifier = language.languageCode?.identifier == "zh"
            ? "zh-" + (Locale.Language(identifier: language.maximalIdentifier).script?.identifier ?? "Hans")
            : language.minimalIdentifier
        return interface.localizedString(forIdentifier: identifier) ?? language.minimalIdentifier
    }

    /// Sorted by Chinese name, in pinyin order.
    public static func byName(_ languages: [Locale.Language]) -> [Locale.Language] {
        languages.map { ($0, name($0)) }
            .sorted { $0.1.compare($1.1, locale: interface) == .orderedAscending }
            .map(\.0)
    }

    /// camelCase and PascalCase, snake_case and words with digits, and ALL-CAPS.
    private static let identifier = try! NSRegularExpression(
        pattern: #"\b(?:[A-Za-z]*[a-z][A-Z][A-Za-z0-9]*|[A-Za-z0-9]*[_0-9][A-Za-z0-9_]*|[A-Z]{2,})\b"#)
    private static let cjkRanges: [ClosedRange<UInt32>] = [0x3400...0x4DBF, 0x4E00...0x9FFF, 0x3040...0x30FF, 0xAC00...0xD7AF]
}
