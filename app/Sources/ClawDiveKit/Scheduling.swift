import CoreGraphics
import Foundation

/// A saved task that is due to start by itself.
public struct ScheduledStart: Equatable {
    public let name: String
    /// When it was planned to start, and the latest it may still start.
    public let planned: Date
    public let startBy: Date
    /// Whether it runs without questions.
    public let unasked: Bool
}

/// What the engine says about the schedules at one moment: the output of
/// `task due --json`.
public struct ScheduleOutlook: Equatable {
    public let due: [ScheduledStart]
    /// Starts that can no longer happen in time: the task and when it was
    /// planned.
    public let missed: [(name: String, planned: Date)]
    /// The next start after now, of any task.
    public let next: (name: String, at: Date)?

    public static func == (left: ScheduleOutlook, right: ScheduleOutlook) -> Bool {
        left.due == right.due && left.missed.map(\.name) == right.missed.map(\.name)
            && left.missed.map(\.planned) == right.missed.map(\.planned) && left.next?.name == right.next?.name
            && left.next?.at == right.next?.at
    }

    /// A time as the engine writes it: the clock on the wall, no zone.
    static func time(_ text: String?, in zone: TimeZone) -> Date? {
        guard let text else { return nil }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = zone
        formatter.dateFormat = "yyyy-MM-dd'T'HH:mm:ss"
        return formatter.date(from: text)
    }

    /// Reads the engine's answer. `nil` if it is not one.
    public init?(output: String, zone: TimeZone = .current) {
        guard let object = (try? JSONSerialization.jsonObject(with: Data(output.utf8))) as? JSONObject,
              let due = object["due"] as? [JSONObject]
        else { return nil }
        self.due = due.compactMap { entry in
            guard let name = entry["name"] as? String,
                  let planned = Self.time(entry["planned"] as? String, in: zone),
                  let startBy = Self.time(entry["start_by"] as? String, in: zone)
            else { return nil }
            return ScheduledStart(
                name: name, planned: planned, startBy: startBy,
                unasked: (entry["unasked"] as? NSNumber)?.boolValue ?? false)
        }
        missed = (object["missed"] as? [JSONObject] ?? []).compactMap { entry in
            guard let name = entry["name"] as? String, let planned = Self.time(entry["planned"] as? String, in: zone)
            else { return nil }
            return (name, planned)
        }
        if let next = object["next"] as? JSONObject, let name = next["name"] as? String,
           let at = Self.time(next["at"] as? String, in: zone)
        {
            self.next = (name, at)
        } else {
            next = nil
        }
    }

    /// A time of day for a line of text: "08:30".
    public static func clock(_ date: Date, zone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = zone
        formatter.dateFormat = "HH:mm"
        return formatter.string(from: date)
    }
}

/// A schedule as it is typed in the review of a recorded task. The engine
/// reads the times and the days; this only hands them over.
public struct ScheduleDraft: Equatable {
    public var enabled = false
    /// Times of day, separated by commas: "08:30, 17:00".
    public var times = ""
    /// Days as a person writes them: "mon-fri", "weekdays", "mon, wed".
    /// Empty for every day.
    public var days = ""
    /// How many minutes late a start may still happen.
    public var lateMinutes = 60

    public init() {}

    /// The engine arguments that give the task `name` this schedule, or
    /// `nil` if it is switched off or names no time. Values are given with
    /// `=` and the name after `--`, so that none is read as an option.
    public func arguments(name: String) -> [String]? {
        let times = times.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard enabled, !times.isEmpty else { return nil }
        var arguments = ["task", "schedule"]
        arguments += times.map { "--at=\($0)" }
        arguments.append("--days=\(days.trimmingCharacters(in: .whitespaces))")
        arguments.append("--late=\(max(0, lateMinutes))")
        arguments += ["--", name.trimmingCharacters(in: .whitespacesAndNewlines)]
        return arguments
    }
}

/// Whether the screen is locked. A task on the screen cannot run then:
/// there is nothing to see and nothing takes input.
public enum ScreenLock {
    /// Reads it from what the window server says about the session.
    static func isLocked(in session: [String: Any]?) -> Bool {
        guard let session else { return false }
        if let locked = session["CGSSessionScreenIsLocked"] as? NSNumber, locked.boolValue { return true }
        // A session that is not on the console, as during fast user
        // switching, has no screen to work on either.
        if let onConsole = session["kCGSSessionOnConsoleKey"] as? NSNumber, !onConsole.boolValue { return true }
        return false
    }

    public static var isLocked: Bool {
        isLocked(in: CGSessionCopyCurrentDictionary() as? [String: Any])
    }
}
