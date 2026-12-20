import Foundation

/// Notices that someone has finished speaking: speech was heard, and then
/// it has been quiet for a while.
///
/// It is fed the loudness of each piece of sound from the microphone and
/// answers once, when the pause is long enough. Before any speech it never
/// answers, so a window that is opened and left alone keeps listening.
///
/// What counts as speech is measured against the room: the detector keeps
/// track of the quietest level it has heard lately and asks for several
/// times that, with a floor for a silent room. A steady hum is therefore
/// not speech, and a pause is still found above it.
public struct PauseDetector {
    /// How long it has to stay quiet after speech.
    public var pause: TimeInterval
    /// How much speech there has to be before a pause counts.
    public var leastSpeech: TimeInterval = 0.3
    /// The lowest loudness that can be speech, however quiet the room.
    public var floor: Float = 0.008
    /// How many times louder than the room speech has to be.
    public var aboveRoom: Float = 3.5

    private var room: Float?
    private var spoken: TimeInterval = 0
    private var quiet: TimeInterval = 0
    private var answered = false

    public init(pause: TimeInterval = 1.6) {
        self.pause = pause
    }

    /// Whether speech has been heard so far.
    public var heardSpeech: Bool { spoken >= leastSpeech }

    /// Takes the loudness of the next piece of sound, lasting `duration`
    /// seconds, and returns `true` the one time the speaker has paused for
    /// long enough.
    public mutating func hear(loudness: Float, for duration: TimeInterval) -> Bool {
        guard !answered, duration > 0, loudness.isFinite else { return false }
        // The room's level follows a quieter sound within half a second and
        // a louder one very slowly, over a minute, so that a sentence does
        // not raise it: the gaps between words bring it back down long before.
        if let known = room {
            let within = loudness < known ? 0.5 : 60.0
            room = known + (loudness - known) * Float(min(duration / within, 1))
        } else {
            room = loudness
        }
        let isSpeech = loudness > max(floor, (room ?? 0) * aboveRoom)
        if isSpeech {
            spoken += duration
            quiet = 0
            return false
        }
        guard heardSpeech else {
            // A click or a cough is forgotten; speech has to hold on.
            spoken = max(0, spoken - duration)
            return false
        }
        quiet += duration
        if quiet >= pause {
            answered = true
            return true
        }
        return false
    }

    /// The loudness of a piece of sound: the root of the mean square of its
    /// samples, which lie between -1 and 1.
    public static func loudness(of samples: UnsafeBufferPointer<Float>) -> Float {
        guard !samples.isEmpty else { return 0 }
        var sum: Float = 0
        for sample in samples {
            sum += sample * sample
        }
        return (sum / Float(samples.count)).squareRoot()
    }
}
