import Foundation

/// What a set of files looked like at one moment: when each was last
/// written and how large it is.
public struct BuildStamp: Equatable {
    struct Entry: Equatable {
        let modified: Date
        let size: Int
    }

    let entries: [String: Entry]

    /// The stamp of `paths`, or `nil` while one of them is missing, as it
    /// is for a moment when a build replaces it.
    public init?(of paths: [String]) {
        var entries: [String: Entry] = [:]
        for path in paths {
            guard let found = try? FileManager.default.attributesOfItem(atPath: path),
                  let modified = found[.modificationDate] as? Date,
                  let size = (found[.size] as? NSNumber)?.intValue
            else { return nil }
            entries[path] = Entry(modified: modified, size: size)
        }
        self.entries = entries
    }
}

/// Notices that the app on disk is no longer the one that is running: a
/// newer build has been put in its place.
///
/// macOS keeps running the program it started, whatever happens to the
/// file, so an updated app goes unnoticed until someone quits it. The app
/// asks this at intervals and, once the answer is yes, restarts itself.
///
/// A build writes its files and then signs them, which writes them again.
/// The answer is therefore yes only after the files have differed from
/// those the app started from and then stayed the same for several checks.
public final class BuildWatch {
    private let paths: [String]
    private let started: BuildStamp?
    private var seen: BuildStamp?
    private var unchanged = 0
    /// How many checks in a row the new files have to stay the same.
    public var steadyChecks = 2

    /// Watches the files at `paths` as they are now.
    public init(paths: [String]) {
        self.paths = paths
        started = BuildStamp(of: paths)
    }

    /// Whether a newer build is in place and complete. Call it at regular
    /// intervals; it stays `true` once it has been.
    public func check() -> Bool {
        guard let started, let now = BuildStamp(of: paths), now != started else {
            seen = nil
            unchanged = 0
            return false
        }
        if now == seen {
            unchanged += 1
        } else {
            seen = now
            unchanged = 0
        }
        return unchanged >= steadyChecks
    }
}

/// Starts the app again once this copy of it has quit.
public enum Relaunch {
    /// The argument the restarted app is given, so that it can say what
    /// happened.
    public static let marker = "--restarted-after-update"

    /// The arguments for `/bin/sh` that wait for the process `pid` to end
    /// and then open the app at `bundle`. The values are handed over as
    /// arguments, not written into the script, so a path with spaces or
    /// quotes in it is safe.
    public static func arguments(waitingFor pid: Int32, bundle: String) -> [String] {
        let script = #"while /bin/kill -0 "$1" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open "$2" --args "$3""#
        return ["-c", script, "clawdive-relaunch", String(pid), bundle, marker]
    }

    /// Starts the waiting process. Returns whether it started; the caller
    /// then quits.
    public static func start(waitingFor pid: Int32, bundle: String) -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = arguments(waitingFor: pid, bundle: bundle)
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        return (try? process.run()) != nil
    }
}
