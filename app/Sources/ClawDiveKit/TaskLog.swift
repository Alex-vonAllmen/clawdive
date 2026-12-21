import Foundation

/// A record of what happened in each task: every step, what came of it,
/// what the model said, and how the task ended.
///
/// The status panel shows one message at a time and then it is gone. This
/// is where to look afterwards for why a task went the way it did. Each
/// task gets a file of its own under `~/Library/Logs/ClawDive/tasks`,
/// readable by the user only, and the oldest are removed beyond `keep`.
///
/// The files hold the task as it was given and the actions as they are
/// shown on the screen, typed text included. They hold no screenshots.
public final class TaskLog {
    public let folder: URL
    /// How many tasks are kept.
    public var keep = 50
    private var handle: FileHandle?

    public init(folder: URL) {
        self.folder = folder
    }

    /// The folder the app uses.
    public static var standardFolder: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/ClawDive/tasks")
    }

    private static func stamp(_ date: Date, _ format: String) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = format
        return formatter.string(from: date)
    }

    /// Starts the file for a new task.
    public func begin(task: String, at date: Date = Date()) {
        end()
        let manager = FileManager.default
        try? manager.createDirectory(at: folder, withIntermediateDirectories: true)
        var file = folder.appendingPathComponent(Self.stamp(date, "yyyy-MM-dd HH.mm.ss") + ".log")
        var copy = 2
        while manager.fileExists(atPath: file.path) {
            file = folder.appendingPathComponent(Self.stamp(date, "yyyy-MM-dd HH.mm.ss") + " \(copy).log")
            copy += 1
        }
        guard manager.createFile(atPath: file.path, contents: nil, attributes: [.posixPermissions: 0o600]) else {
            return
        }
        handle = try? FileHandle(forWritingTo: file)
        note("task: \(task)", at: date)
        prune()
    }

    /// Adds a line to the current task's file, with the time in front.
    public func note(_ line: String, at date: Date = Date()) {
        guard let handle, let data = "\(Self.stamp(date, "HH:mm:ss"))  \(line)\n".data(using: .utf8) else { return }
        try? handle.write(contentsOf: data)
    }

    /// Closes the current task's file.
    public func end() {
        try? handle?.close()
        handle = nil
    }

    /// The task files, newest first.
    public var files: [URL] {
        let found = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        // The names begin with the date and time, so their order is the order of the tasks.
        return found.filter { $0.pathExtension == "log" }.sorted { $0.lastPathComponent > $1.lastPathComponent }
    }

    /// The file of the most recent task, if there is one.
    public var latest: URL? { files.first }

    private func prune() {
        for old in files.dropFirst(max(keep, 1)) {
            try? FileManager.default.removeItem(at: old)
        }
    }

    /// The line that records one message from the engine, or `nil` for a
    /// message that says nothing about how the task went.
    public static func line(for message: JSONObject) -> String? {
        func text(_ key: String) -> String {
            (message[key] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        func number(_ key: String) -> Int? {
            (message[key] as? NSNumber)?.intValue
        }
        switch message["type"] as? String {
        case "step":
            var line = "step \(number("number") ?? 0)"
            if let most = number("max") { line += " of \(most)" }
            line += ": \(text("action"))"
            if !text("note").isEmpty { line += "  [\(text("note"))]" }
            return line
        case "result":
            if message["ok"] as? Bool == false {
                return "    did not work: \(text("text"))"
            }
            return text("text").isEmpty ? nil : "    \(text("text"))"
        case "skipped":
            return "    not run: \(text("action")) (\(text("reason")))"
        case "info":
            return text("text").isEmpty ? nil : "    note: \(text("text"))"
        case "model_text":
            return text("text").isEmpty ? nil : "    the model said: \(text("text"))"
        case "confirm":
            return "    asked for approval: \(text("action"))"
        case "ask":
            return "    asked the user: \(text("question"))"
        case "finished":
            var line = "ended: \(text("outcome"))"
            if let steps = number("steps") { line += " after \(steps) step(s)" }
            if !text("text").isEmpty { line += ": \(text("text"))" }
            if let usage = message["usage"] as? JSONObject, let summary = usage["summary"] as? [String] {
                line += summary.map { "\n          \($0)" }.joined()
            }
            // Where the task's time went: the model, the screenshots, the
            // actions, the pauses, and waiting for the user.
            if let timings = message["timings_ms"] as? JSONObject, let summary = timings["summary"] as? String {
                line += "\n          \(summary)"
            }
            return line
        default:
            return nil
        }
    }
}
