import Foundation
import MeerkatKit
import Observation
import Translation

/// Languages this phone can translate replies into. Empty below iOS 26.4, and where Translation offers none,
/// which hides every translation entry.
@MainActor @Observable final class TranslationLanguages {
    private(set) var supported: [Locale.Language] = []

    var isAvailable: Bool { !supported.isEmpty }

    func load() async {
        guard #available(iOS 26.4, *) else { return }
        supported = await LanguageAvailability().supportedLanguages
    }

    /// `stored` is the `translationTarget` setting: empty follows the system language.
    func target(stored: String) -> Locale.Language? {
        TranslationLanguage.target(stored: stored, preferred: Locale.preferredLanguages, supported: supported)
    }

    static func name(_ language: Locale.Language) -> String { TranslationLanguage.name(language) }
}
