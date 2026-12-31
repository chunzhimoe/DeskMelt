import Foundation
import Synchronization

/// Shared UI translations (`zh-Hans`, `en`, `ja`). Language selection follows an explicit user override or OS settings.
public enum L10n {
    public static let supportedLanguages = ["zh-Hans", "en", "ja"]
    private static let overrideDefaultsKey = "EasyAppPreferredLanguage"
    private static let overrideLanguage = Mutex<String?>(nil)

    /// Optional explicit language override (`"zh-Hans"`, `"en"`, `"ja"`, or `nil` for system default).
    public static var languageOverride: String? {
        get {
            if let inMemory = overrideLanguage.withLock({ $0 }) { return inMemory }
            let stored = UserDefaults.standard.string(forKey: overrideDefaultsKey)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return (stored?.isEmpty == false) ? stored : nil
        }
        set {
            let normalized = newValue?.trimmingCharacters(in: .whitespacesAndNewlines)
            let finalValue = (normalized?.isEmpty == false) ? normalized : nil
            overrideLanguage.withLock { $0 = finalValue }
            if let finalValue {
                UserDefaults.standard.set(finalValue, forKey: overrideDefaultsKey)
            } else {
                UserDefaults.standard.removeObject(forKey: overrideDefaultsKey)
            }
        }
    }

    /// Localizes a complete sentence while preserving typed interpolation and plural rules.
    /// `language` is for previews and tests; normal app code uses `languageOverride` or the OS-selected language.
    public static func text(_ value: String.LocalizationValue, language: String? = nil) -> String {
        let effective = language ?? languageOverride
        return String(localized: value, bundle: bundle(for: effective), locale: Locale(identifier: preferredLanguage(effective)))
    }

    /// Localizes existing printf-based statistics. Keep argument types identical in every translation.
    public static func format(_ key: String, _ arguments: CVarArg..., language: String? = nil) -> String {
        let effective = language ?? languageOverride
        let template = bundle(for: effective).localizedString(forKey: key, value: nil, table: nil)
        return String(format: template, arguments: arguments)
    }

    /// Resolves the localization bundle from the host `.app`'s `Contents/Resources/` first (for standalone CLT
    /// and Xcode app bundles), falling back to SwiftPM's `Bundle.module` for package tests and CLI tools.
    private static let resourceBundle: Bundle = {
        if let url = Bundle.main.resourceURL?.appendingPathComponent("DeskMeltKit_DMLocalization.bundle"),
           let bundle = Bundle(url: url)
        {
            return bundle
        }
        return .module
    }()

    static func bundle(for language: String?) -> Bundle {
        guard let language else { return resourceBundle }
        let match = preferredLanguage(language)
        guard let path = resourceBundle.path(forResource: match, ofType: "lproj"),
              let bundle = Bundle(path: path) else { return resourceBundle }
        return bundle
    }

    /// Normalizes Simplified Chinese tags (`zh-CN`, `zh-SG`, `zh-Hans-CN`, `zh`) so `zh-Hans.lproj` always matches.
    public static func normalizeLanguageTag(_ tag: String) -> String {
        let lower = tag.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().replacingOccurrences(of: "_", with: "-")
        if lower == "zh" || lower == "zh-cn" || lower == "zh-sg" || lower == "zh-hans" || lower.hasPrefix("zh-hans-") {
            return "zh-Hans"
        }
        return tag
    }

    private static func preferredLanguage(_ language: String?) -> String {
        guard let language else {
            let systemPreferred = Locale.preferredLanguages.map(normalizeLanguageTag)
            if !systemPreferred.isEmpty {
                return Bundle.preferredLocalizations(from: resourceBundle.localizations,
                                                     forPreferences: systemPreferred + ["en"]).first ?? "en"
            }
            return resourceBundle.preferredLocalizations.first ?? "en"
        }
        let normalized = normalizeLanguageTag(language)
        return Bundle.preferredLocalizations(from: resourceBundle.localizations,
                                             forPreferences: [normalized, "en"]).first ?? "en"
    }
}
