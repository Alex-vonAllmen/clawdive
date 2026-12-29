import AppKit
import ScreenCaptureKit

/// A screenshot of the main display. Bytes and two numbers: it can be
/// handed from one thread to another as it is.
public struct Capture: Sendable {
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

/// The most recent capture as it was taken, kept so that its text can be
/// read on request.
public struct LastCapture {
    /// The image at the display's own resolution.
    public let image: CGImage
    public let screenWidth: Int
    public let screenHeight: Int
}

/// Holds the most recent capture. Captures are taken and read on
/// different threads.
private final class LastCaptureBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value: LastCapture?

    func set(_ capture: LastCapture) {
        lock.lock()
        defer { lock.unlock() }
        value = capture
    }

    func get() -> LastCapture? {
        lock.lock()
        defer { lock.unlock() }
        return value
    }
}

/// Screen capture through ScreenCaptureKit, in this process.
public enum ScreenCapture {
    private static let lastBox = LastCaptureBox()

    /// The most recent capture, if one has been taken.
    public static var last: LastCapture? { lastBox.get() }

    /// How many pixels the display has per point, as a whole number: 2 on
    /// a Retina display.
    private static func pixelsPerPoint(of display: SCDisplay) -> Int {
        guard let mode = CGDisplayCopyDisplayMode(display.displayID), mode.width > 0 else { return 1 }
        return min(max(mode.pixelWidth / mode.width, 1), 3)
    }

    /// `image` drawn at a smaller size.
    private static func scaled(_ image: CGImage, width: Int, height: Int) -> CGImage? {
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { return nil }
        context.interpolationQuality = .medium
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        return context.makeImage()
    }

    /// Whether Screen Recording has been granted to this app.
    public static var isPermitted: Bool { CGPreflightScreenCaptureAccess() }

    /// Asks macOS to show its Screen Recording prompt, if it has not yet.
    public static func requestPermission() {
        _ = CGRequestScreenCaptureAccess()
    }

    /// Captures the main display, leaving out this app's own windows, so
    /// that its overlays never reach the model, and the windows of the
    /// apps named in `withoutApps`, which the user keeps private.
    ///
    /// The image is taken at the display's own resolution and kept as
    /// `last`, so that small text in it can be read. What is returned for
    /// the engine is that image at one pixel per point.
    public static func captureMainDisplay(quality: Double = 0.8, withoutApps names: [String] = []) async throws -> Capture {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let mainID = CGMainDisplayID()
        guard let display = content.displays.first(where: { $0.displayID == mainID }) ?? content.displays.first
        else { throw CaptureError.noDisplay }

        let ownProcess = ProcessInfo.processInfo.processIdentifier
        // A private app is found by its name or its bundle identifier, and
        // also by the process of every window whose owner is such an app.
        // The second is how the engine finds the windows it blacks out, so
        // the two agree.
        var privateProcesses = Set<Int32>()
        if !names.isEmpty, let windows = WindowList.onScreen() {
            privateProcesses = WindowList.privateProcesses(in: windows, names: names)
        }
        let leftOut = content.applications.filter { app in
            app.processID == ownProcess || privateProcesses.contains(app.processID)
                || WindowList.isPrivate(app.applicationName, bundle: app.bundleIdentifier, among: names)
        }
        let filter = SCContentFilter(display: display, excludingApplications: leftOut, exceptingWindows: [])

        let scale = pixelsPerPoint(of: display)
        let configuration = SCStreamConfiguration()
        configuration.width = display.width * scale
        configuration.height = display.height * scale
        configuration.showsCursor = true

        let full = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
        lastBox.set(LastCapture(image: full, screenWidth: display.width, screenHeight: display.height))
        // The engine scales the image for the model anyway, so a smaller
        // one costs nothing but saves encoding and sending four times the
        // pixels. If it cannot be made, the full image is sent.
        let image = scale > 1 ? (scaled(full, width: display.width, height: display.height) ?? full) : full
        let bitmap = NSBitmapImageRep(cgImage: image)
        guard let jpeg = bitmap.representation(using: .jpeg, properties: [.compressionFactor: quality])
        else { throw CaptureError.encodingFailed }
        return Capture(jpeg: jpeg, screenWidth: display.width, screenHeight: display.height)
    }
}
