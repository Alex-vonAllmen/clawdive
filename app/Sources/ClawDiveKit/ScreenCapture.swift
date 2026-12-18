import AppKit
import ScreenCaptureKit

/// A screenshot of the main display.
public struct Capture {
    /// The image as JPEG.
    public let jpeg: Data
    /// The display's size in points, the unit input events use.
    public let screenWidth: Int
    public let screenHeight: Int
}

public enum CaptureError: LocalizedError {
    case noDisplay
    case encodingFailed

    public var errorDescription: String? {
        switch self {
        case .noDisplay: return "no display to capture"
        case .encodingFailed: return "the screenshot could not be encoded"
        }
    }
}

/// Screen capture through ScreenCaptureKit, in this process.
public enum ScreenCapture {
    /// Whether Screen Recording has been granted to this app.
    public static var isPermitted: Bool { CGPreflightScreenCaptureAccess() }

    /// Asks macOS to show its Screen Recording prompt, if it has not yet.
    public static func requestPermission() {
        _ = CGRequestScreenCaptureAccess()
    }

    /// Captures the main display at one pixel per point, leaving out this
    /// app's own windows so that its overlays never reach the model.
    public static func captureMainDisplay(quality: Double = 0.8) async throws -> Capture {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let mainID = CGMainDisplayID()
        guard let display = content.displays.first(where: { $0.displayID == mainID }) ?? content.displays.first
        else { throw CaptureError.noDisplay }

        let ownProcess = ProcessInfo.processInfo.processIdentifier
        let ownApps = content.applications.filter { $0.processID == ownProcess }
        let filter = SCContentFilter(display: display, excludingApplications: ownApps, exceptingWindows: [])

        let configuration = SCStreamConfiguration()
        configuration.width = display.width
        configuration.height = display.height
        configuration.showsCursor = true

        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
        let bitmap = NSBitmapImageRep(cgImage: image)
        guard let jpeg = bitmap.representation(using: .jpeg, properties: [.compressionFactor: quality])
        else { throw CaptureError.encodingFailed }
        return Capture(jpeg: jpeg, screenWidth: display.width, screenHeight: display.height)
    }
}
