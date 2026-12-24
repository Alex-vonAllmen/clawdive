import AppKit

public enum InputError: LocalizedError {
    case eventCreation
    case unknownKey(Character)
    case failed(String)

    public var errorDescription: String? {
        switch self {
        case .eventCreation: return "could not create an input event"
        case .unknownKey(let character):
            return "the key \"\(character)\" is not on the current keyboard layout, so it cannot be combined with modifiers"
        case .failed(let message): return message
        }
    }
}

/// Turns approved actions into mouse and keyboard events.
///
/// `perform` blocks while it waits between events, so call it off the main
/// thread. Posted events are silently dropped by macOS unless Accessibility
/// has been granted to this app.
public final class InputDriver {
    /// Marks events posted by this driver, so the app's own key monitor can
    /// tell them from the user's.
    public static let eventTag: Int64 = 0x434C_4456

    /// Whether Accessibility has been granted to this app.
    public static var isTrusted: Bool { AXIsProcessTrusted() }

    private let source = CGEventSource(stateID: .hidSystemState)
    private let layout: [Character: KeyStroke]

    /// `layout` comes from `KeyMap.currentLayout()`, read on the main thread.
    public init(layout: [Character: KeyStroke]) {
        self.layout = layout
    }

    /// Performs one action.
    public func perform(_ action: DesktopAction) throws {
        switch action {
        case .click(let x, let y, let button, let count):
            try click(at: CGPoint(x: x, y: y), button: button, count: count)
        case .move(let x, let y):
            try move(to: CGPoint(x: x, y: y))
        case .drag(let fromX, let fromY, let toX, let toY):
            try drag(from: CGPoint(x: fromX, y: fromY), to: CGPoint(x: toX, y: toY))
        case .scroll(let x, let y, let dx, let dy):
            try scroll(at: CGPoint(x: x, y: y), dx: dx, dy: dy)
        case .type(let text, let paste):
            if paste {
                try pasteText(text)
            } else {
                try typeText(text)
            }
        case .key(let modifiers, let key):
            try press(key, modifiers: modifiers)
        case .openApp(let name):
            try openApp(name)
        }
    }

    // MARK: Pointer

    private func pause(_ seconds: TimeInterval) {
        Thread.sleep(forTimeInterval: seconds)
    }

    private func post(_ event: CGEvent) {
        event.setIntegerValueField(.eventSourceUserData, value: Self.eventTag)
        event.post(tap: .cghidEventTap)
    }

    private func mouse(_ type: CGEventType, at point: CGPoint, button: CGMouseButton, clickState: Int64? = nil) throws {
        guard let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: point, mouseButton: button)
        else { throw InputError.eventCreation }
        if let clickState {
            event.setIntegerValueField(.mouseEventClickState, value: clickState)
        }
        event.flags = []
        post(event)
    }

    private func move(to point: CGPoint) throws {
        try mouse(.mouseMoved, at: point, button: .left)
        pause(0.04)
    }

    private func click(at point: CGPoint, button: MouseButton, count: Int) throws {
        let down: CGEventType
        let up: CGEventType
        let cgButton: CGMouseButton
        switch button {
        case .left: (down, up, cgButton) = (.leftMouseDown, .leftMouseUp, .left)
        case .right: (down, up, cgButton) = (.rightMouseDown, .rightMouseUp, .right)
        case .middle: (down, up, cgButton) = (.otherMouseDown, .otherMouseUp, .center)
        }
        try move(to: point)
        for click in 1...max(1, min(count, 3)) {
            try mouse(down, at: point, button: cgButton, clickState: Int64(click))
            pause(0.015)
            try mouse(up, at: point, button: cgButton, clickState: Int64(click))
            pause(0.07)
        }
    }

    private func drag(from start: CGPoint, to end: CGPoint) throws {
        let steps = 16
        try move(to: start)
        try mouse(.leftMouseDown, at: start, button: .left, clickState: 1)
        // Whatever goes wrong on the way, the button is let go: a drag
        // that fails must not leave the mouse held down.
        var released = false
        defer {
            if !released {
                try? mouse(.leftMouseUp, at: end, button: .left, clickState: 1)
            }
        }
        pause(0.09)
        for step in 1...steps {
            let t = CGFloat(step) / CGFloat(steps)
            let point = CGPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t)
            try mouse(.leftMouseDragged, at: point, button: .left, clickState: 1)
            pause(0.012)
        }
        pause(0.07)
        try mouse(.leftMouseUp, at: end, button: .left, clickState: 1)
        released = true
    }

    private func scroll(at point: CGPoint, dx: Int, dy: Int) throws {
        try move(to: point)
        // Quartz: positive wheel1 scrolls up, positive wheel2 scrolls left.
        // Actions: positive dy scrolls down, positive dx scrolls right.
        guard let event = CGEvent(
            scrollWheelEvent2Source: source, units: .line, wheelCount: 2,
            wheel1: Int32(-dy), wheel2: Int32(-dx), wheel3: 0)
        else { throw InputError.eventCreation }
        post(event)
    }

    // MARK: Keyboard

    private func keyEvent(code: UInt16, flags: CGEventFlags, down: Bool, text: String? = nil) throws {
        guard let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(code), keyDown: down)
        else { throw InputError.eventCreation }
        if let text {
            let units = Array(text.utf16)
            event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
        }
        event.flags = flags
        post(event)
    }

    private func tap(code: UInt16, flags: CGEventFlags) throws {
        try keyEvent(code: code, flags: flags, down: true)
        pause(0.012)
        try keyEvent(code: code, flags: flags, down: false)
        pause(0.012)
    }

    /// Types key by key. Each character rides on a key event, so this does
    /// not depend on the keyboard layout; line breaks and tabs go as keys.
    private func typeText(_ text: String) throws {
        var previousWasReturn = false
        for character in text {
            switch character {
            case "\n" where previousWasReturn:
                break
            case "\n", "\r", "\r\n":
                try tap(code: 0x24, flags: [])
            case "\t":
                try tap(code: 0x30, flags: [])
            default:
                let text = String(character)
                try keyEvent(code: 0, flags: [], down: true, text: text)
                try keyEvent(code: 0, flags: [], down: false, text: text)
                pause(0.004)
            }
            previousWasReturn = character == "\r"
        }
    }

    /// Enters text through the clipboard, then puts back everything that was
    /// on it, of every type. Pasted text is not altered by autocorrect.
    private func pasteText(_ text: String) throws {
        let pasteboard = NSPasteboard.general
        let saved: [[(NSPasteboard.PasteboardType, Data)]] = (pasteboard.pasteboardItems ?? []).map { item in
            item.types.compactMap { type in item.data(forType: type).map { (type, $0) } }
        }
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
        pause(0.06)

        defer {
            // The app reads the clipboard when it handles the key, which can
            // lag behind the key event.
            pause(0.4)
            pasteboard.clearContents()
            let items = saved.map { entries -> NSPasteboardItem in
                let item = NSPasteboardItem()
                for (type, data) in entries {
                    item.setData(data, forType: type)
                }
                return item
            }
            if !items.isEmpty {
                pasteboard.writeObjects(items)
            }
        }
        try press(.character("v"), modifiers: .command)
    }

    private func eventFlags(for modifiers: KeyModifiers) -> CGEventFlags {
        var flags: CGEventFlags = []
        if modifiers.contains(.command) { flags.insert(.maskCommand) }
        if modifiers.contains(.shift) { flags.insert(.maskShift) }
        if modifiers.contains(.option) { flags.insert(.maskAlternate) }
        if modifiers.contains(.control) { flags.insert(.maskControl) }
        if modifiers.contains(.function) { flags.insert(.maskSecondaryFn) }
        return flags
    }

    /// Named keys in the function area carry the "function" flag on real
    /// keyboards, and the arrows also the "numeric pad" flag.
    private static let functionArea: Set<String> = [
        "forward_delete", "home", "end", "page_up", "page_down", "up", "down", "left", "right",
    ]
    private static let arrows: Set<String> = ["up", "down", "left", "right"]

    private func press(_ key: KeySpec, modifiers: KeyModifiers) throws {
        var flags = eventFlags(for: modifiers)
        switch key {
        case .named(let name, let keyCode):
            let isFunctionKey = name.hasPrefix("f") && Int(name.dropFirst()) != nil
            if Self.functionArea.contains(name) || isFunctionKey {
                flags.insert(.maskSecondaryFn)
            }
            if Self.arrows.contains(name) {
                flags.insert(.maskNumericPad)
            }
            try tap(code: keyCode, flags: flags)
        case .character(let character):
            if let stroke = layout[character] ?? KeyMap.usKeyStroke(for: character) {
                if stroke.shift {
                    flags.insert(.maskShift)
                }
                try tap(code: stroke.code, flags: flags)
            } else if modifiers.isEmpty {
                try typeText(String(character))
            } else {
                throw InputError.unknownKey(character)
            }
        }
    }

    // MARK: Apps

    /// Opens an app by name and waits until it is in front, so that the next
    /// action reaches it.
    private func openApp(_ name: String) throws {
        let before = NSWorkspace.shared.frontmostApplication?.processIdentifier
        // The app the name stands for, where it is found: the lookup the
        // engine was answered from when it asked which app this is, so
        // that what opens is what the user's lists were applied to. A
        // name that is not found is left to macOS to make sense of.
        let found = InstalledApps.find(name)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        process.arguments = ["-a", found?.path ?? name]
        let errors = Pipe()
        process.standardError = errors
        process.standardOutput = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            let message = String(data: errors.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            throw InputError.failed("could not open \"\(name)\": \(message.trimmingCharacters(in: .whitespacesAndNewlines))")
        }

        // The bundle's file name ("Notes.app") is the same in every
        // language, unlike the name shown to the user.
        let wanted = (found?.name ?? name).lowercased()
        func target() -> pid_t? {
            NSWorkspace.shared.runningApplications.first { app in
                app.bundleURL?.deletingPathExtension().lastPathComponent.lowercased() == wanted
            }?.processIdentifier
        }
        // A launch can take longer than a switch, and macOS does not always
        // hand the focus to an app that something else opened. After the
        // first wait the app is asked once more and given the time a launch
        // takes. One that still is not in front is an error: the next keys
        // would go to whatever is there instead.
        let again = Date().addingTimeInterval(4)
        let deadline = Date().addingTimeInterval(14)
        let fallback = Date().addingTimeInterval(1.5)
        var askedAgain = false
        while Date() < deadline {
            let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
            if let target = target() {
                if front == target { return }
                if !askedAgain, Date() > again {
                    askedAgain = true
                    _ = NSRunningApplication(processIdentifier: target)?.activate(options: [])
                }
            } else if front != before || Date() > fallback {
                // The app could not be matched by name: settle for a change
                // of the front app, or a short wait.
                return
            }
            pause(0.08)
        }
        let there = NSWorkspace.shared.frontmostApplication?.localizedName ?? "another app"
        throw InputError.failed(
            "\"\(name)\" was opened but had not come to the front after 14 s; \(there) is in front, "
                + "and keys sent now would go there. Look at the screen before going on."
        )
    }
}
