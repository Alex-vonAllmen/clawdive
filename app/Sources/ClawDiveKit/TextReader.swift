import CoreGraphics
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

    /// The lines of text in `image`, a capture of a display that is
    /// `screenWidth` by `screenHeight` points.
    public static func lines(in image: CGImage, screenWidth: Int, screenHeight: Int) throws -> [TextLineInfo] {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        // A key or token is not a word: correcting it towards one would
        // change the very characters that are looked for.
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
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
