import Foundation

/// What a look for a newer release found, as `clawdive update check
/// --json` reports it.
///
/// The app decides nothing about updates. The engine asks for the latest
/// release, compares, downloads and checks; this is how the app reads what
/// it was told.
public struct UpdateFinding: Equatable {
    /// The version in use.
    public let current: String
    /// The latest release.
    public let latest: String
    /// Whether the release is later than the version in use.
    public let newer: Bool
    /// The release's page.
    public let page: String
    /// What the release says about itself.
    public let notes: String
    /// Whether the engine can put it in place itself.
    public let installable: Bool
    /// Why not, if it cannot.
    public let notInstallable: String

    /// Reads the engine's answer. `nil` if it is not one.
    public init?(output: String) {
        guard let data = output.data(using: .utf8),
            let json = (try? JSONSerialization.jsonObject(with: data)) as? JSONObject,
            let latest = json["latest"] as? String
        else { return nil }
        self.current = json["current"] as? String ?? ""
        self.latest = latest
        self.newer = (json["newer"] as? NSNumber)?.boolValue ?? false
        self.page = json["page"] as? String ?? ""
        self.notes = json["notes"] as? String ?? ""
        self.installable = (json["installable"] as? NSNumber)?.boolValue ?? false
        self.notInstallable = json["not_installable"] as? String ?? ""
    }

    /// Why the look itself failed, from the engine's answer.
    public static func problem(output: String) -> String? {
        guard let data = output.data(using: .utf8),
            let json = (try? JSONSerialization.jsonObject(with: data)) as? JSONObject
        else { return nil }
        return json["error"] as? String
    }
}

/// How an installation ended, as `clawdive update install --json` reports it.
public struct UpdateOutcome: Equatable {
    /// The version now in place, if one is.
    public let installed: String?
    /// Why nothing was installed, if nothing was.
    public let error: String?
    /// The update is signed differently from the app in use, and was not
    /// installed for that reason alone.
    public let signedDifferently: Bool
    /// Whether macOS keeps the app's permissions across the update.
    public let keepsPermissions: Bool

    public init?(output: String) {
        guard let data = output.data(using: .utf8),
            let json = (try? JSONSerialization.jsonObject(with: data)) as? JSONObject
        else { return nil }
        installed = json["installed"] as? String
        error = json["error"] as? String
        signedDifferently = (json["signed_differently"] as? NSNumber)?.boolValue ?? false
        keepsPermissions = (json["keeps_permissions"] as? NSNumber)?.boolValue ?? false
        if installed == nil && error == nil {
            return nil
        }
    }
}

/// When the app looks for a newer release by itself.
public enum UpdateSchedule {
    /// How long it waits between two looks.
    public static let interval: TimeInterval = 24 * 60 * 60

    /// Whether a look is due: none was made yet, or the last one was a day
    /// ago or more. A last look that lies in the future, after the clock
    /// was set back, counts as none.
    public static func isDue(last: Date?, now: Date) -> Bool {
        guard let last, last <= now else { return true }
        return now.timeIntervalSince(last) >= interval
    }

    /// The arguments that install the latest release in place of `app`.
    public static func installArguments(app: String, acceptNewSignature: Bool) -> [String] {
        var arguments = ["update", "install", "--json", "--app", app]
        if acceptNewSignature {
            arguments.append("--accept-new-signature")
        }
        return arguments
    }
}
