import Foundation

/// What an engine in a terminal and the program that takes its screenshots
/// say to each other.
///
/// The engine starts the app's program with `--capture` and asks for each
/// screenshot on its standard input, a line each: `capture` and the names
/// of the apps the user keeps private, as a JSON array. The answer comes
/// on standard output: `ok WIDTH HEIGHT BYTES` and that many bytes of
/// JPEG, or `error` and a reason. Before any request the program says
/// whether it may record the screen.
public enum CaptureWire {
    /// The argument that makes the app's program take screenshots for an
    /// engine and nothing else.
    public static let argument = "--capture"

    /// The first line when the screen may be recorded.
    public static let ready = "ready"
    /// The first line when it may not. The engine then does without.
    public static let unpermitted = "ready unpermitted"

    /// The private apps' names from a request. `nil` for a line that is
    /// not a request, which is answered with an error and never with a
    /// screenshot that leaves out less than was asked.
    public static func names(fromRequest line: String) -> [String]? {
        let line = line.trimmingCharacters(in: .whitespacesAndNewlines)
        let word = "capture"
        if line == word { return [] }
        guard line.hasPrefix(word + " ") else { return nil }
        let rest = line.dropFirst(word.count).trimmingCharacters(in: .whitespaces)
        guard let data = rest.data(using: .utf8),
              let names = try? JSONSerialization.jsonObject(with: data) as? [String]
        else { return nil }
        return names
    }

    /// The line before a screenshot's bytes.
    public static func header(screenWidth: Int, screenHeight: Int, bytes: Int) -> String {
        "ok \(screenWidth) \(screenHeight) \(bytes)"
    }

    /// The line for a screenshot that could not be taken. One line,
    /// whatever the reason holds.
    public static func failure(_ reason: String) -> String {
        let flat = reason.split(whereSeparator: \.isNewline).joined(separator: " ")
        return "error " + (flat.isEmpty ? "unknown" : flat)
    }
}
