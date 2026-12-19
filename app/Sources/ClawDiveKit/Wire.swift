import Foundation

/// One message of the engine protocol: a JSON object.
public typealias JSONObject = [String: Any]

/// Encoding and decoding of protocol lines. See `docs/engine-protocol.md`.
public enum Wire {
    /// The protocol version this app speaks.
    public static let protocolVersion = 1

    /// Parses one line. Returns `nil` unless it is a JSON object.
    public static func decode(_ line: String) -> JSONObject? {
        guard let data = line.data(using: .utf8) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? JSONObject
    }

    /// Serialises a message as a single line, without the line break.
    public static func encode(_ message: JSONObject) -> String? {
        guard JSONSerialization.isValidJSONObject(message),
              let data = try? JSONSerialization.data(withJSONObject: message, options: [])
        else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

/// Turns a stream of bytes into complete lines. Bytes after the last line
/// break are kept until the rest of that line arrives.
public struct LineBuffer {
    private var pending = Data()

    public init() {}

    /// Adds bytes and returns every line they complete, without blank ones.
    public mutating func append(_ chunk: Data) -> [String] {
        pending.append(chunk)
        var lines: [String] = []
        while let newline = pending.firstIndex(of: 0x0A) {
            let lineData = pending.subdata(in: pending.startIndex..<newline)
            pending.removeSubrange(pending.startIndex...newline)
            guard let line = String(data: lineData, encoding: .utf8) else { continue }
            if !line.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                lines.append(line)
            }
        }
        return lines
    }
}
