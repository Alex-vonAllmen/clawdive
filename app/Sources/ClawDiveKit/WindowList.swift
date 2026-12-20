import AppKit
import CoreGraphics

/// A window on the screen, as the engine is told about it.
public struct WindowInfo: Equatable {
    /// The name of the app that owns it.
    public let app: String
    /// That app's process.
    public let pid: Int32
    /// Where it is, in points from the top left of the main display.
    public let x: Double
    public let y: Double
    public let w: Double
    public let h: Double
    /// The window level. 0 is an ordinary app window.
    public let layer: Int
    /// Whether this window hides what is behind it. This app leaves the
    /// user's private apps out of its captures, so an ordinary opaque
    /// window in front of a private one shows nothing of it.
    public let covers: Bool

    /// The window as it is written in a `windows` reply.
    public var wire: JSONObject {
        ["app": app, "x": x, "y": y, "w": w, "h": h, "layer": layer, "covers": covers]
    }
}

/// The windows on the screen, from the window server. Used to keep the
/// apps the user calls private out of what the model sees.
public enum WindowList {
    /// Every window on the screen, front to back. `nil` if the window
    /// server gives no list.
    public static func onScreen() -> [WindowInfo]? {
        let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
        guard let raw = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] else { return nil }
        return parse(raw, ownPID: ProcessInfo.processInfo.processIdentifier)
    }

    /// Reads the window server's entries. This app's own windows are left
    /// out, as they are left out of every capture; so are windows that are
    /// fully transparent, and entries without an owner or a size.
    static func parse(_ raw: [[String: Any]], ownPID: Int32) -> [WindowInfo] {
        raw.compactMap { entry in
            guard let app = entry[kCGWindowOwnerName as String] as? String,
                  let bounds = entry[kCGWindowBounds as String] as? [String: Any],
                  let x = number(bounds["X"]), let y = number(bounds["Y"]),
                  let w = number(bounds["Width"]), let h = number(bounds["Height"]),
                  w > 0, h > 0
            else { return nil }
            let pid = (entry[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value ?? 0
            let alpha = number(entry[kCGWindowAlpha as String]) ?? 1
            if pid == ownPID || alpha <= 0 { return nil }
            let layer = (entry[kCGWindowLayer as String] as? NSNumber)?.intValue ?? 0
            return WindowInfo(app: app, pid: pid, x: x, y: y, w: w, h: h, layer: layer, covers: layer == 0 && alpha >= 1)
        }
    }

    private static func number(_ value: Any?) -> Double? {
        guard let value = (value as? NSNumber)?.doubleValue, value.isFinite else { return nil }
        return value
    }

    /// An app's name as it is compared: without regard to case, and
    /// without a trailing ".app". The engine compares the same way.
    static func plain(_ name: String) -> String {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return name.hasSuffix(".app") ? String(name.dropLast(4)) : name
    }

    /// Whether `app` is one of the apps named in `names`.
    public static func isPrivate(_ app: String, among names: [String]) -> Bool {
        let app = plain(app)
        return names.contains { plain($0) == app }
    }

    /// The processes that own a window of an app named in `names`.
    public static func privateProcesses(in windows: [WindowInfo], names: [String]) -> Set<Int32> {
        Set(windows.filter { isPrivate($0.app, among: names) }.map(\.pid))
    }
}
