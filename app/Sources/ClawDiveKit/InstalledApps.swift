import AppKit

/// An app on this Mac: where it is, what it is called, and its bundle
/// identifier.
public struct InstalledApp: Equatable {
    /// Where the app is.
    public let path: String
    /// What it is called: the name of its folder, without ".app".
    public let name: String
    /// Its bundle identifier, such as `com.apple.Safari`. Empty for an app
    /// that names none.
    public let bundle: String

    public init(path: String, name: String, bundle: String) {
        self.path = path
        self.name = name
        self.bundle = bundle
    }

    /// What is written on one of the user's lists for this app: its
    /// identifier, which stays the same in every language and whatever the
    /// app is renamed to, or its name where it has no identifier.
    public var entry: String { bundle.isEmpty ? name : bundle }
}

/// Finding apps on this Mac: by the name a model or a list gives, by
/// bundle identifier, or by where they are.
public enum InstalledApps {
    /// Where apps are looked for by name, in this order. `home` is the
    /// user's home folder.
    static func folders(home: String) -> [String] {
        [
            "/Applications",
            "/System/Applications",
            "/System/Cryptexes/App/System/Applications",
            "/Applications/Utilities",
            "/System/Applications/Utilities",
            home + "/Applications",
            "/System/Library/CoreServices",
            "/System/Library/CoreServices/Applications",
        ]
    }

    /// Whether `text` is spelt like a bundle identifier: parts of letters,
    /// digits, "-" and "_" with dots between them, and at least one dot.
    public static func looksLikeIdentifier(_ text: String) -> Bool {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count >= 2, text.count <= 255, !text.hasPrefix("-") else { return false }
        return parts.allSatisfy { part in
            !part.isEmpty && part.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }
        }
    }

    /// The paths an app called `name` could have, in the order they are
    /// tried. Nothing for what cannot be an app's name.
    static func candidates(for name: String, home: String) -> [String] {
        var name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if name.lowercased().hasSuffix(".app") { name = String(name.dropLast(4)) }
        guard !name.isEmpty, !name.contains("/"), name != ".", name != "..", !name.contains(where: \.isNewline)
        else { return [] }
        return folders(home: home).map { "\($0)/\(name).app" }
    }

    /// The app in the folder at `url`, read from the folder itself. `nil`
    /// if there is no app there.
    public static func at(_ url: URL) -> InstalledApp? {
        let url = url.standardizedFileURL
        var isFolder: ObjCBool = false
        guard url.pathExtension.lowercased() == "app",
              FileManager.default.fileExists(atPath: url.path, isDirectory: &isFolder), isFolder.boolValue
        else { return nil }
        let bundle = Bundle(url: url)?.bundleIdentifier ?? ""
        return InstalledApp(
            path: url.path, name: url.deletingPathExtension().lastPathComponent,
            bundle: looksLikeIdentifier(bundle) ? bundle : "")
    }

    /// The app that `text` stands for: a path to an app, a bundle
    /// identifier, or a name. A name is looked for among the apps that are
    /// running, by the name of their folder and by the name macOS shows,
    /// and then in the folders apps are kept in. `nil` if none is found.
    public static func find(_ text: String) -> InstalledApp? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }
        if text.contains("/") {
            return text.hasPrefix("/") ? at(URL(fileURLWithPath: text)) : nil
        }
        if looksLikeIdentifier(text), let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: text),
           let app = at(url) {
            return app
        }
        let wanted = WindowList.plain(text)
        let running = NSWorkspace.shared.runningApplications.first { app in
            guard let url = app.bundleURL else { return false }
            return url.deletingPathExtension().lastPathComponent.lowercased() == wanted
                || app.localizedName?.lowercased() == wanted
        }
        if let url = running?.bundleURL, let app = at(url) {
            return app
        }
        for path in candidates(for: text, home: NSHomeDirectory()) {
            if let app = at(URL(fileURLWithPath: path)) {
                return app
            }
        }
        return nil
    }
}

/// A line of one of the user's lists of apps, with what to show for it.
public struct AppEntry: Equatable, Identifiable {
    /// The line as it is written in the config file: a bundle identifier
    /// or a name.
    public let entry: String
    /// What the app is called. The line itself where the app was not found.
    public let name: String
    /// Where the app is on this Mac. Empty if it was not found.
    public let path: String
    /// Whether the line is the app's bundle identifier.
    public let byIdentifier: Bool

    public init(entry: String, name: String, path: String, byIdentifier: Bool) {
        self.entry = entry
        self.name = name
        self.path = path
        self.byIdentifier = byIdentifier
    }

    /// The line as the engine compares it.
    public var id: String { WindowList.plain(entry) }

    /// The line of a list for `app`.
    public init(_ app: InstalledApp) {
        self.init(entry: app.entry, name: app.name, path: app.path, byIdentifier: !app.bundle.isEmpty)
    }

    /// The line `entry`, with the app that `find` says it stands for.
    public init(entry: String, find: (String) -> InstalledApp? = InstalledApps.find) {
        let entry = entry.trimmingCharacters(in: .whitespacesAndNewlines)
        if let app = find(entry) {
            let byIdentifier = !app.bundle.isEmpty && WindowList.plain(app.bundle) == WindowList.plain(entry)
            self.init(entry: entry, name: app.name, path: app.path, byIdentifier: byIdentifier)
        } else {
            self.init(entry: entry, name: entry, path: "", byIdentifier: false)
        }
    }

    /// What is said under the app's name.
    public var caption: String {
        if path.isEmpty { return "not found on this Mac" }
        return byIdentifier ? entry : "by name"
    }
}

/// An app with what ClawDive may do in it.
public struct AppRightRow: Equatable, Identifiable {
    public var app: AppEntry
    /// "full", "read" or "never".
    public var right: String
    public var id: String { app.id }

    public init(app: AppEntry, right: String) {
        self.app = app
        self.right = right
    }
}

/// An app that can be kept out of screenshots, and whether it is.
public struct PrivateAppRow: Equatable, Identifiable {
    public var app: AppEntry
    public var on: Bool
    public var id: String { app.id }

    public init(app: AppEntry, on: Bool) {
        self.app = app
        self.on = on
    }
}

/// The lists of apps as rows of the settings window, and back.
public enum AppRows {
    private static func sorted<Row>(_ rows: [Row], app: (Row) -> AppEntry) -> [Row] {
        rows.sorted { one, other in
            let (a, b) = (app(one), app(other))
            let order = a.name.localizedCaseInsensitiveCompare(b.name)
            return order == .orderedSame ? a.id < b.id : order == .orderedAscending
        }
    }

    /// The three lists as rows, by name. An app on more than one list gets
    /// the row the engine would go by: never before looking, looking before
    /// everything.
    public static func rights(
        full: [String], read: [String], never: [String],
        describe: (String) -> AppEntry = { AppEntry(entry: $0) }
    ) -> [AppRightRow] {
        var rows: [AppRightRow] = []
        for (list, right) in [(never, "never"), (read, "read"), (full, "full")] {
            for entry in list {
                let app = describe(entry)
                if !app.id.isEmpty, !rows.contains(where: { $0.id == app.id }) {
                    rows.append(AppRightRow(app: app, right: right))
                }
            }
        }
        return sorted(rows) { $0.app }
    }

    /// The entries of the rows with this right, as they go into the file.
    public static func entries(_ rows: [AppRightRow], right: String) -> [String] {
        rows.filter { $0.right == right }.map(\.app.entry)
    }

    /// The apps kept out of screenshots as rows: those on the list switched
    /// on, and those the user switched off earlier, which this app
    /// remembers, switched off.
    public static func privateRows(
        listed: [String], off: [String], describe: (String) -> AppEntry = { AppEntry(entry: $0) }
    ) -> [PrivateAppRow] {
        var rows: [PrivateAppRow] = []
        for (list, on) in [(listed, true), (off, false)] {
            for entry in list {
                let app = describe(entry)
                if !app.id.isEmpty, !rows.contains(where: { $0.id == app.id }) {
                    rows.append(PrivateAppRow(app: app, on: on))
                }
            }
        }
        return sorted(rows) { $0.app }
    }

    /// The entries of the rows that are switched on, or off.
    public static func entries(_ rows: [PrivateAppRow], on: Bool) -> [String] {
        rows.filter { $0.on == on }.map(\.app.entry)
    }

    /// Whether two lists name the same apps, in whatever order and
    /// spelling of case.
    public static func same(_ one: [String], _ other: [String]) -> Bool {
        Set(one.map(WindowList.plain)) == Set(other.map(WindowList.plain))
    }

    /// `rows` with `app` added with `right`. A row that already stands for
    /// the app, by the same line or by where the app is, is kept with its
    /// right, and written by identifier from now on.
    public static func adding(_ app: InstalledApp, right: String, to rows: [AppRightRow]) -> [AppRightRow] {
        let new = AppEntry(app)
        var rows = rows
        if let index = rows.firstIndex(where: { $0.id == new.id || (!$0.app.path.isEmpty && $0.app.path == new.path) }) {
            rows[index].app = new
        } else {
            rows.append(AppRightRow(app: new, right: right))
        }
        return sorted(rows) { $0.app }
    }

    /// `rows` with `app` added, switched on. A row that already stands for
    /// the app is switched on, and written by identifier from now on.
    public static func adding(_ app: InstalledApp, to rows: [PrivateAppRow]) -> [PrivateAppRow] {
        let new = AppEntry(app)
        var rows = rows
        if let index = rows.firstIndex(where: { $0.id == new.id || (!$0.app.path.isEmpty && $0.app.path == new.path) }) {
            rows[index] = PrivateAppRow(app: new, on: true)
        } else {
            rows.append(PrivateAppRow(app: new, on: true))
        }
        return sorted(rows) { $0.app }
    }
}
