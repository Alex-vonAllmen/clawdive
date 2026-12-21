import Foundation

/// A stored credential as the engine lists it: what is not secret about
/// it. The app never holds a stored password; it hands a new one to the
/// engine once, which puts it in the Keychain.
public struct StoredCredential: Equatable {
    public let name: String
    /// The web site it is for, or empty if it is for an app.
    public let site: String
    /// The app it is for, or empty if it is for a site.
    public let app: String
    public let username: String

    /// What it is for, in words.
    public var place: String { site.isEmpty ? "the app \(app)" : site }

    /// Reads the output of `credential list --json`. `nil` if it is not that.
    public static func list(output: String) -> [StoredCredential]? {
        guard let object = (try? JSONSerialization.jsonObject(with: Data(output.utf8))) as? JSONObject,
              let listed = object["credentials"] as? [JSONObject]
        else { return nil }
        return listed.compactMap { entry in
            guard let name = entry["name"] as? String else { return nil }
            return StoredCredential(
                name: name, site: entry["site"] as? String ?? "", app: entry["app"] as? String ?? "",
                username: entry["username"] as? String ?? "")
        }
    }

    /// The engine arguments that store a credential. The password is not
    /// among them: it goes to the engine on its standard input, where it
    /// does not show in the list of running processes. Values are given
    /// with `=` and the name after `--`, so that none is read as an option.
    public static func addArguments(name: String, place: String, isApp: Bool, username: String) -> [String] {
        let trimmed = { (text: String) in text.trimmingCharacters(in: .whitespacesAndNewlines) }
        var arguments = ["credential", "add", (isApp ? "--app=" : "--site=") + trimmed(place)]
        if !trimmed(username).isEmpty {
            arguments.append("--username=" + trimmed(username))
        }
        arguments += ["--", trimmed(name).lowercased()]
        return arguments
    }
}
