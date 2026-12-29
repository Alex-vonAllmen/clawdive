import AppKit

/// What a key press is recorded as.
public enum RecordedKey: Equatable {
    /// A character. It is counted and not kept: a password typed while
    /// recording must not end up in a file.
    case typed
    /// A key that is not a character, or a shortcut, by name: `return`,
    /// `cmd+c`.
    case named(String)

    /// Sorts a key press into the two.
    ///
    /// With Command or Control held it is a shortcut, and which one is
    /// worth knowing: copy, paste, a new tab. Return, Tab, Escape, the
    /// arrows and the delete keys are named too. Everything else is
    /// typing, Space and what Option produces included.
    public static func of(held: KeyModifiers, keyCode: UInt16, characters: String?) -> RecordedKey {
        if !held.isDisjoint(with: [.command, .control]) {
            if let shortcut = ShortcutText.config(held: held.subtracting(.function), keyCode: keyCode, characters: characters) {
                return .named(shortcut)
            }
            return .typed
        }
        if let name = ShortcutText.named[keyCode], name != "space" {
            return .named(held.contains(.shift) ? "shift+\(name)" : name)
        }
        return .typed
    }
}

/// Records a person doing a task, for its steps to be worked out
/// afterwards: a picture of the screen every second, and what their hands
/// did.
///
/// What is kept of the hands: where a click went, that the wheel was
/// used, which shortcuts and special keys were pressed, and how many
/// characters were typed. Which characters is never kept.
///
/// The pictures leave out this app's own windows and those of the apps
/// the user keeps private, as every capture does. Anything else that was
/// on the screen is in them.
///
/// It is used from two threads and says so with `@unchecked Sendable`,
/// which the compiler cannot check; the rule it stands for is this. The
/// main thread starts and stops it and owns the event monitor and the
/// timer. Everything a recording changes as it runs, the file, the counts
/// and the flags, is touched on the recorder's own queue only. What
/// `start` sets before the timer runs is only read afterwards.
public final class TaskRecorder: @unchecked Sendable {
    /// The folder the recording is written to.
    public let folder: URL
    /// The longest a recording runs before it stops by itself.
    public static let longest: TimeInterval = 600
    /// The name of the list of frames and events in the folder.
    public static let manifest = "recording.jsonl"

    private let privateApps: [String]
    private let queue = DispatchQueue(label: "clawdive.recorder")
    private var handle: FileHandle?
    private var began = Date()
    private var frames = 0
    private var typed = 0
    private var typedAt: TimeInterval = 0
    private var lastScroll: TimeInterval = -10
    private var wroteScreen = false
    private var timer: DispatchSourceTimer?
    private var monitor: Any?
    private var capturing = false
    /// The recording has reached its longest length and takes no more
    /// pictures. On the recorder's queue.
    private var atLimit = false
    private var onLimit: (() -> Void)?

    public init(folder: URL, privateApps: [String]) {
        self.folder = folder
        self.privateApps = privateApps
    }

    /// A line of the list: one JSON object.
    static func line(_ object: JSONObject) -> String? {
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else {
            return nil
        }
        return String(decoding: data, as: UTF8.self)
    }

    /// A position as the list has it: points from the top left of the
    /// main display, from AppKit's, which counts from the bottom left.
    static func fromTopLeft(_ point: CGPoint, screenHeight: CGFloat) -> (x: Int, y: Int) {
        (Int(point.x.rounded()), Int((screenHeight - point.y).rounded()))
    }

    /// Starts recording. `onLimit` is called on the main thread if the
    /// recording reaches its longest length; it is still running then, and
    /// the caller stops it.
    public func start(onLimit: @escaping () -> Void) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let list = folder.appendingPathComponent(Self.manifest)
        FileManager.default.createFile(atPath: list.path, contents: nil, attributes: [.posixPermissions: 0o600])
        handle = try FileHandle(forWritingTo: list)
        began = Date()
        self.onLimit = onLimit

        let events: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .keyDown, .scrollWheel]
        monitor = NSEvent.addGlobalMonitorForEvents(matching: events) { [weak self] event in
            self?.note(event)
        }
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now(), repeating: 1.0)
        timer.setEventHandler { [weak self] in self?.tick() }
        timer.resume()
        self.timer = timer
    }

    /// Stops recording and finishes the list. Returns once everything is
    /// written.
    public func stop() {
        if let monitor {
            NSEvent.removeMonitor(monitor)
        }
        monitor = nil
        timer?.cancel()
        timer = nil
        queue.sync {
            flushTyped()
            try? handle?.close()
            handle = nil
        }
    }

    /// Seconds since the recording began.
    private var now: TimeInterval { Date().timeIntervalSince(began) }

    /// On the recorder's queue.
    private func write(_ object: JSONObject) {
        guard let handle, let line = Self.line(object) else { return }
        try? handle.write(contentsOf: Data((line + "\n").utf8))
    }

    /// Writes how many characters were typed since the last entry. On the
    /// recorder's queue, before any other entry, so that the order holds.
    private func flushTyped() {
        guard typed > 0 else { return }
        write(["t": typedAt, "typed": typed])
        typed = 0
    }

    /// Takes in one of the person's own events. On the main thread.
    private func note(_ event: NSEvent) {
        // What the agent does is not the person's doing. Nothing of the
        // agent's runs while a recording does, but its mark costs nothing
        // to check.
        if event.cgEvent?.getIntegerValueField(.eventSourceUserData) == InputDriver.eventTag { return }
        let t = now
        switch event.type {
        case .leftMouseDown, .rightMouseDown:
            let height = NSScreen.screens.first?.frame.height ?? 0
            let at = Self.fromTopLeft(NSEvent.mouseLocation, screenHeight: height)
            let button = event.type == .leftMouseDown ? "left" : "right"
            queue.async {
                self.flushTyped()
                self.write(["t": t, "click": ["x": at.x, "y": at.y, "button": button]])
            }
        case .scrollWheel:
            queue.async {
                // A scroll is dozens of events; one entry a second is enough.
                guard t - self.lastScroll >= 1 else { return }
                self.lastScroll = t
                self.flushTyped()
                self.write(["t": t, "scroll": [:] as JSONObject])
            }
        case .keyDown:
            var held: KeyModifiers = []
            let flags = event.modifierFlags
            if flags.contains(.command) { held.insert(.command) }
            if flags.contains(.shift) { held.insert(.shift) }
            if flags.contains(.option) { held.insert(.option) }
            if flags.contains(.control) { held.insert(.control) }
            // The character is looked at here to tell a shortcut from
            // typing, and goes no further than this line.
            let key = RecordedKey.of(held: held, keyCode: event.keyCode, characters: event.charactersIgnoringModifiers)
            queue.async {
                switch key {
                case .typed:
                    self.typed += 1
                    self.typedAt = t
                case .named(let name):
                    self.flushTyped()
                    self.write(["t": t, "key": name])
                }
            }
        default:
            break
        }
    }

    /// Takes one picture. On the recorder's queue.
    private func tick() {
        guard !atLimit else { return }
        let t = now
        if t > Self.longest {
            // The timer is the main thread's to cancel, which it does when
            // the caller stops the recording on this call.
            atLimit = true
            let onLimit = self.onLimit
            DispatchQueue.main.async { onLimit?() }
            return
        }
        // A capture that takes longer than a second is not piled upon.
        guard !capturing else { return }
        capturing = true
        let app = NSWorkspace.shared.frontmostApplication?.localizedName
        let page = PageAddress.inFront()
        let privateApps = self.privateApps
        Task { [weak self] in
            let capture = try? await ScreenCapture.captureMainDisplay(quality: 0.6, withoutApps: privateApps)
            guard let self else { return }
            self.queue.async {
                self.capturing = false
                guard let capture, self.handle != nil else { return }
                if !self.wroteScreen {
                    self.wroteScreen = true
                    self.write(["screen": ["w": capture.screenWidth, "h": capture.screenHeight]])
                }
                let name = String(format: "%06d.jpg", self.frames)
                guard (try? capture.jpeg.write(to: self.folder.appendingPathComponent(name))) != nil else { return }
                self.frames += 1
                self.flushTyped()
                var entry: JSONObject = ["t": t, "frame": name]
                if let app { entry["app"] = app }
                if let page { entry["page"] = page }
                self.write(entry)
            }
        }
    }
}
