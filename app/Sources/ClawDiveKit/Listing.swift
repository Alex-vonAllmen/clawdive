import Foundation

/// What an approval prompt names that is on none of the user's lists: a
/// web site, an app, or both. The prompt offers to put it on the list, so
/// that it is not asked about in the next task.
public struct Listing: Equatable {
    /// The site, as the engine names it: a host without `www.`.
    public let site: String?
    /// The app, by the name its window has.
    public let app: String?
    /// The app's bundle identifier, where the engine knows it. The app is
    /// then listed by it, and is known whatever it is called.
    public let bundle: String?
    /// What the action needs in the app: "read" or "full".
    public let right: String

    /// Reads the `site` and `app` of a `confirm` request. `nil` if it
    /// names neither, which is the case for most prompts.
    public init?(request: JSONObject) {
        let named = { (text: String?) -> String? in
            guard let text = text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty,
                  !text.contains(where: \.isNewline)
            else { return nil }
            return text
        }
        let app = request["app"] as? JSONObject
        site = named(request["site"] as? String)
        self.app = named(app?["name"] as? String)
        let bundle = self.app == nil ? nil : named(app?["bundle"] as? String)
        self.bundle = bundle.flatMap { InstalledApps.looksLikeIdentifier($0) ? $0 : nil }
        right = (app?["right"] as? String) == "read" ? "read" : "full"
        if site == nil, self.app == nil { return nil }
    }

    /// The engine commands that put it on the lists. The name comes after
    /// `--`, so that one that starts with a dash is still read as a name:
    /// an app's name can be text the model chose.
    public var commands: [[String]] {
        var commands: [[String]] = []
        if let site { commands.append(["sites", "allow", "--", site]) }
        if let app {
            if let bundle {
                // Listed by identifier. A line that has the app by its
                // name would otherwise go on deciding with its own right.
                commands.append(["apps", "remove", "--", app])
                commands.append(["apps", "allow", "--right", right, "--", bundle])
            } else {
                commands.append(["apps", "allow", "--right", right, "--", app])
            }
        }
        return commands
    }

    /// What is put on the lists, for a line of the task record.
    public var names: String {
        [site, app].compactMap { $0 }.joined(separator: " and ")
    }

    /// What the Always Allow button does, for the prompt.
    public var explanation: String {
        var parts: [String] = []
        if let site { parts.append("\(site) on your list of sites") }
        if let app {
            parts.append(
                right == "read"
                    ? "\(app) on your list of apps, for looking around (typing and changing are still asked about)"
                    : "\(app) on your list of apps, for everything")
        }
        return "Always Allow also puts " + parts.joined(separator: " and ")
            + ", so that you are not asked again. You can change the lists in Settings."
    }
}
