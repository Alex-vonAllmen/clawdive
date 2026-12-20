import CoreGraphics
import CoreText
import Foundation
import Vision

/// A line of text read in a screenshot, with its place on the screen.
public struct TextLineInfo: Equatable {
    public let text: String
    /// In points from the top left of the display.
    public let x: Double
    public let y: Double
    public let w: Double
    public let h: Double

    /// The line as it is written in a `read_text` reply.
    public var wire: JSONObject {
        ["text": text, "x": x, "y": y, "w": w, "h": h]
    }
}

/// Reads the text in a screenshot on this Mac, with Apple's Vision
/// framework. Nothing leaves the machine for it.
///
/// The engine uses the result to black out lines that hold what looks
/// like a secret before the screenshot is sent to a model. The text
/// itself is not sent.
public enum TextReader {
    /// How far a line's box is grown on each side, in points. The box
    /// Vision reports hugs the letters, and a blacked-out line should not
    /// show the tops and tails of what was there.
    static let margin = 3.0

    /// One read at a time. A read that arrives while the first one is still
    /// preparing waits for it here and is then quick, where a second read
    /// started beside it would wait as long.
    private static let gate = NSLock()
    private static let state = NSLock()
    private static var warm = false

    /// Whether a read has finished in this process, so that the next one
    /// takes a fraction of a second.
    public static var isWarm: Bool {
        state.lock()
        defer { state.unlock() }
        return warm
    }

    /// Makes the first read, on a small image drawn here, so that a task
    /// does not have to wait for it.
    ///
    /// The first time a newly installed program reads text, macOS prepares
    /// its recognition, and that took 43 to 47 seconds on an M2 MacBook Air
    /// with macOS 27, whatever the size of the image. Every read after it,
    /// in this run of the app and in later ones, took about a quarter of a
    /// second. Call this once when the app starts, off the main thread.
    public static func warmUp() {
        guard !isWarm, let image = sample() else { return }
        _ = try? lines(in: image, screenWidth: image.width, screenHeight: image.height)
    }

    /// A small white image with one word on it.
    static func sample() -> CGImage? {
        let (width, height) = (320, 80)
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { return nil }
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let text = NSAttributedString(
            string: "READY",
            attributes: [
                NSAttributedString.Key(kCTFontAttributeName as String): CTFontCreateWithName("Helvetica" as CFString, 40, nil),
                NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(gray: 0, alpha: 1),
            ])
        context.textPosition = CGPoint(x: 20, y: 24)
        CTLineDraw(CTLineCreateWithAttributedString(text), context)
        return context.makeImage()
    }

    /// The lines of text in `image`, a capture of a display that is
    /// `screenWidth` by `screenHeight` points.
    public static func lines(in image: CGImage, screenWidth: Int, screenHeight: Int) throws -> [TextLineInfo] {
        gate.lock()
        defer { gate.unlock() }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        // A key or token is not a word: correcting it towards one would
        // change the very characters that are looked for.
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
        state.lock()
        warm = true
        state.unlock()
        return (request.results ?? []).compactMap { observation in
            guard let best = observation.topCandidates(1).first else { return nil }
            return place(best.string, box: observation.boundingBox, screenWidth: screenWidth, screenHeight: screenHeight)
        }
    }

    /// Turns the box Vision reports, in fractions of the image measured
    /// from the bottom left, into points from the top left.
    static func place(_ text: String, box: CGRect, screenWidth: Int, screenHeight: Int) -> TextLineInfo {
        let (across, down) = (Double(screenWidth), Double(screenHeight))
        let left = max(0, Double(box.minX) * across - margin)
        let top = max(0, (1 - Double(box.maxY)) * down - margin)
        let right = min(across, Double(box.maxX) * across + margin)
        let bottom = min(down, (1 - Double(box.minY)) * down + margin)
        return TextLineInfo(text: text, x: left, y: top, w: max(0, right - left), h: max(0, bottom - top))
    }
}
