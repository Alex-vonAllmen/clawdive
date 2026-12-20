import AVFoundation
import Foundation
import Speech

/// How a spoken task becomes text, as the engine reports it in `ready`.
public struct VoiceSettings: Equatable {
    public enum Engine: String {
        /// macOS's own speech recognition.
        case apple
        /// The transcription model in the engine's configuration.
        case model
    }

    public var engine = Engine.apple
    /// The language spoken, as a locale such as "de-CH". Empty for the
    /// Mac's own.
    public var language = ""
    /// With `apple`: never let the recording leave this Mac.
    public var onDeviceOnly = true

    public init() {}

    /// Reads the `voice` object of the engine's `ready` message. What is
    /// missing or unknown keeps the careful default.
    public init(wire: JSONObject?) {
        guard let wire else { return }
        if let name = wire["engine"] as? String, let engine = Engine(rawValue: name) {
            self.engine = engine
        }
        language = (wire["language"] as? String ?? "").trimmingCharacters(in: .whitespaces)
        onDeviceOnly = (wire["on_device_only"] as? NSNumber)?.boolValue ?? true
    }

    public var locale: Locale {
        language.isEmpty ? Locale.current : Locale(identifier: language)
    }
}

/// A recording as a WAV file.
public enum Wav {
    /// One channel of samples between -1 and 1, as 16-bit PCM.
    public static func encode(_ samples: [Float], sampleRate: Int) -> Data {
        let dataBytes = samples.count * 2
        var wav = Data(capacity: 44 + dataBytes)
        func append32(_ value: Int) { withUnsafeBytes(of: UInt32(value).littleEndian) { wav.append(contentsOf: $0) } }
        func append16(_ value: Int) { withUnsafeBytes(of: UInt16(value).littleEndian) { wav.append(contentsOf: $0) } }
        wav.append(contentsOf: Array("RIFF".utf8))
        append32(36 + dataBytes)
        wav.append(contentsOf: Array("WAVEfmt ".utf8))
        append32(16)                // the size of the format block
        append16(1)                 // PCM
        append16(1)                 // one channel
        append32(sampleRate)
        append32(sampleRate * 2)    // bytes a second
        append16(2)                 // bytes a sample
        append16(16)                // bits a sample
        wav.append(contentsOf: Array("data".utf8))
        append32(dataBytes)
        for sample in samples {
            let scaled = (max(-1, min(1, sample)) * 32767).rounded()
            withUnsafeBytes(of: Int16(scaled).littleEndian) { wav.append(contentsOf: $0) }
        }
        return wav
    }
}

public enum DictationError: LocalizedError, Equatable {
    case microphoneDenied
    case speechDenied
    case unsupportedLanguage(String)
    case notOnDevice(String)
    case noMicrophone
    case dictationOff
    case failed(String)

    /// What macOS reported when its recognition ended by itself.
    ///
    /// One failure is told apart, because its own text does not say what to
    /// do: with Siri and Dictation both switched off, macOS recognises no
    /// speech for any app, and it does not offer to switch them on when an
    /// app asks for speech recognition.
    public static func ended(with error: Error) -> DictationError {
        let reported = error as NSError
        let off = (reported.domain == "kLSRErrorDomain" && reported.code == 201)
            || reported.localizedDescription.localizedCaseInsensitiveContains("Siri and Dictation")
        return off ? .dictationOff : .failed(reported.localizedDescription)
    }

    public var errorDescription: String? {
        switch self {
        case .microphoneDenied:
            return "ClawDive may not use the microphone. Allow it in System Settings > Privacy & Security > Microphone."
        case .speechDenied:
            return "ClawDive may not use speech recognition. Allow it in System Settings > Privacy & Security > Speech Recognition."
        case .unsupportedLanguage(let language):
            return "macOS has no speech recognition for \(language) right now."
        case .notOnDevice(let language):
            return "macOS cannot recognise \(language) on this Mac alone and would send the recording to Apple. "
                + "Allow that with on_device_only = false under [voice], or use a voice model."
        case .noMicrophone:
            return "No microphone was found."
        case .dictationOff:
            return "macOS recognises speech only while Dictation or Siri is switched on. Switch Dictation on in "
                + "System Settings > Keyboard, or let a voice model turn speech into text (Settings > Models), which needs neither."
        case .failed(let reason):
            return "Listening stopped: \(reason)"
        }
    }
}

/// Listens to the microphone for one spoken task.
///
/// With macOS's own recognition the text arrives while the user speaks.
/// With a model, the recording is kept and handed over when listening
/// stops, for the engine to transcribe.
///
/// Use it from the main thread. Its callbacks arrive there too.
public final class Dictation {
    /// The longest a task is listened to.
    public static let longest: TimeInterval = 120

    private let settings: VoiceSettings
    private let audio = AVAudioEngine()
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private let lock = NSLock()
    private var samples: [Float] = []
    private var sampleRate = 0
    private var tapped = false
    public private(set) var isRunning = false

    /// What has been understood so far. Only with macOS's recognition.
    public var onText: ((String) -> Void)?
    /// Listening ended without `stop` or `cancel`: recognition failed, or
    /// the longest time was reached (`nil`).
    public var onEnded: ((DictationError?) -> Void)?
    /// How loud the microphone is right now, from 0 to 1, a few times a
    /// second: for showing that something is being heard.
    public var onLevel: ((Float) -> Void)?
    /// The speaker has said something and then paused. Called once.
    public var onPause: (() -> Void)?
    private var pauses = PauseDetector()

    public init(settings: VoiceSettings) {
        self.settings = settings
    }

    /// Asks for what macOS requires, then starts listening. `started` gets
    /// `nil` once the microphone is open, or the reason it is not.
    public func start(_ started: @escaping (DictationError?) -> Void) {
        AVCaptureDevice.requestAccess(for: .audio) { granted in
            guard granted else {
                DispatchQueue.main.async { started(.microphoneDenied) }
                return
            }
            guard self.settings.engine == .apple else {
                DispatchQueue.main.async { started(self.begin()) }
                return
            }
            SFSpeechRecognizer.requestAuthorization { status in
                DispatchQueue.main.async {
                    started(status == .authorized ? self.begin() : .speechDenied)
                }
            }
        }
    }

    private func begin() -> DictationError? {
        let input = audio.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { return .noMicrophone }

        var request: SFSpeechAudioBufferRecognitionRequest?
        if settings.engine == .apple {
            let language = settings.locale.identifier
            guard let recognizer = SFSpeechRecognizer(locale: settings.locale), recognizer.isAvailable else {
                return .unsupportedLanguage(language)
            }
            let live = SFSpeechAudioBufferRecognitionRequest()
            live.shouldReportPartialResults = true
            if settings.onDeviceOnly {
                // Without this macOS may send the recording to Apple.
                guard recognizer.supportsOnDeviceRecognition else { return .notOnDevice(language) }
                live.requiresOnDeviceRecognition = true
            }
            request = live
            self.request = live
            task = recognizer.recognitionTask(with: live) { [weak self] result, error in
                let text = result?.bestTranscription.formattedString
                let finished = error != nil || (result?.isFinal ?? false)
                let problem = error.map(DictationError.ended(with:))
                DispatchQueue.main.async {
                    guard let self else { return }
                    if let text { self.onText?(text) }
                    guard finished else { return }
                    // After `stop` this is the expected end and says nothing.
                    let unexpected = self.isRunning
                    self.teardown()
                    if unexpected { self.onEnded?(problem) }
                }
            }
        }

        sampleRate = Int(format.sampleRate)
        samples = []
        let keep = settings.engine == .model
        let live = request
        pauses = PauseDetector()
        let rate = format.sampleRate
        input.installTap(onBus: 0, bufferSize: 4096, format: format) { [weak self] buffer, _ in
            live?.append(buffer)
            guard let self, let channel = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return }
            let heard = UnsafeBufferPointer(start: channel, count: Int(buffer.frameLength))
            let loudness = PauseDetector.loudness(of: heard)
            self.lock.lock()
            if keep { self.samples.append(contentsOf: heard) }
            let paused = self.pauses.hear(loudness: loudness, for: Double(buffer.frameLength) / rate)
            self.lock.unlock()
            DispatchQueue.main.async {
                guard self.isRunning else { return }
                self.onLevel?(min(loudness * 12, 1))
                if paused { self.onPause?() }
            }
        }
        tapped = true
        audio.prepare()
        do {
            try audio.start()
        } catch {
            teardown()
            return .failed(error.localizedDescription)
        }
        isRunning = true
        DispatchQueue.main.asyncAfter(deadline: .now() + Dictation.longest) { [weak self] in
            guard let self, self.isRunning else { return }
            self.onEnded?(nil)
        }
        return nil
    }

    /// Stops listening. With a model, returns the recording as a WAV file;
    /// with macOS's recognition, `nil`: the text has been delivered.
    public func stop() -> Data? {
        guard isRunning else { return nil }
        isRunning = false
        closeMicrophone()
        request?.endAudio()
        guard settings.engine == .model else { return nil }
        lock.lock()
        let heard = samples
        samples = []
        lock.unlock()
        return heard.isEmpty ? nil : Wav.encode(heard, sampleRate: sampleRate)
    }

    /// Stops listening and throws away what was heard.
    public func cancel() {
        isRunning = false
        task?.cancel()
        teardown()
    }

    private func closeMicrophone() {
        if tapped {
            audio.inputNode.removeTap(onBus: 0)
            tapped = false
        }
        audio.stop()
    }

    private func teardown() {
        closeMicrophone()
        isRunning = false
        request = nil
        task = nil
        lock.lock()
        samples = []
        lock.unlock()
    }
}
