import AppKit

/// A borderless panel that can take the keyboard without bringing ClawDive
/// to the front, so the app the user was in stays the active one.
final class KeyPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

private func roundedBackground(cornerRadius: CGFloat) -> NSVisualEffectView {
    let view = NSVisualEffectView()
    view.material = .hudWindow
    view.blendingMode = .behindWindow
    view.state = .active
    view.wantsLayer = true
    view.layer?.cornerRadius = cornerRadius
    view.layer?.masksToBounds = true
    return view
}

/// The text window that takes a task, opened with the global shortcut.
///
/// It can also be opened listening, for a task that is spoken. The words
/// appear in the same field, and nothing runs until the user presses Return.
final class Composer: NSObject, NSTextFieldDelegate {
    enum Mode {
        /// The user types.
        case typing
        /// The microphone is open.
        case listening
        /// A recording is being turned into text.
        case transcribing
        /// What was said is in the field, for the user to check and run.
        case review
    }

    /// Called with the task when the user presses Return.
    var onSubmit: ((String) -> Void)?
    /// Called when the user presses Return while the window is listening.
    var onStopListening: (() -> Void)?
    /// Called when the user starts typing while the window is listening.
    var onEdit: (() -> Void)?
    /// Called when the user dismisses the window with Escape.
    var onCancel: (() -> Void)?

    private let panel: KeyPanel
    private let field = NSTextField()
    private let indicator = NSTextField(labelWithString: "")
    /// One line under the field that says what step a spoken task is at
    /// and what the keys do. A typed task has no such line.
    private let caption = NSTextField(labelWithString: "")
    private(set) var mode = Mode.typing
    /// Whether the window was opened for a spoken task. It keeps its
    /// taller shape from listening to running, so that the steps read as
    /// one window and not as one replacing another.
    private var spoken = false
    private var listeningSince = Date()
    private var clock: Timer?
    /// Whether the recording ends by itself when the speaker pauses.
    var stopsAtPause = true

    /// What is in the field, without blank space around it.
    var text: String {
        field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    override init() {
        panel = KeyPanel(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 60),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        super.init()

        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        let background = roundedBackground(cornerRadius: 14)
        background.frame = NSRect(x: 0, y: 0, width: 640, height: 60)
        background.autoresizingMask = [.width, .height]

        field.frame = NSRect(x: 20, y: 14, width: 570, height: 32)
        field.autoresizingMask = [.width]
        field.font = .systemFont(ofSize: 22)
        field.placeholderString = "What should ClawDive do?"
        field.isBordered = false
        field.drawsBackground = false
        field.focusRingType = .none
        field.delegate = self
        background.addSubview(field)

        // A red dot while the microphone is open.
        indicator.frame = NSRect(x: 596, y: 16, width: 28, height: 28)
        indicator.autoresizingMask = [.minXMargin]
        indicator.font = .systemFont(ofSize: 20)
        indicator.alignment = .center
        background.addSubview(indicator)

        caption.frame = NSRect(x: 20, y: 9, width: 600, height: 16)
        caption.autoresizingMask = [.width]
        caption.font = .systemFont(ofSize: 12)
        caption.textColor = .secondaryLabelColor
        caption.lineBreakMode = .byTruncatingTail
        caption.isHidden = true
        background.addSubview(caption)
        panel.contentView = background
    }

    /// Gives the window its shape: one line for a typed task, and a
    /// second, smaller line below it for a spoken one.
    private func shape(spoken: Bool) {
        self.spoken = spoken
        let height: CGFloat = spoken ? 84 : 60
        var frame = panel.frame
        frame.origin.y += frame.height - height
        frame.size.height = height
        panel.setFrame(frame, display: true)
        let line: CGFloat = spoken ? 38 : 14
        field.frame = NSRect(x: 20, y: line, width: 570, height: 32)
        indicator.frame = NSRect(x: 596, y: line + 2, width: 28, height: 28)
        caption.isHidden = !spoken
    }

    /// The caption while the microphone is open, with the time so far.
    private func listeningCaption() -> String {
        let seconds = Int(Date().timeIntervalSince(listeningSince))
        let time = String(format: "%d:%02d", seconds / 60, seconds % 60)
        let end = stopsAtPause ? "stops when you pause, or press Return" : "press Return when you are done"
        return "Recording \(time) · \(end) · Esc cancels"
    }

    /// Shows how loud the microphone is, from 0 to 1: the dot brightens
    /// with the voice, so that it is plain something is being heard.
    func setLevel(_ level: Float) {
        guard mode == .listening else { return }
        indicator.alphaValue = CGFloat(0.3 + 0.7 * min(max(level, 0), 1))
    }

    /// Says what the window is doing: the placeholder explains it, and a
    /// dot shows an open microphone.
    func setMode(_ mode: Mode) {
        self.mode = mode
        clock?.invalidate()
        clock = nil
        indicator.alphaValue = 1
        switch mode {
        case .typing:
            field.placeholderString = "What should ClawDive do?"
            indicator.stringValue = ""
            caption.stringValue = spoken ? "Type the task · Return runs it · Esc cancels" : ""
        case .listening:
            field.placeholderString = "Say the task…"
            indicator.stringValue = "●"
            indicator.textColor = .systemRed
            listeningSince = Date()
            caption.stringValue = listeningCaption()
            let ticking = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in
                guard let self, self.mode == .listening else { return }
                self.caption.stringValue = self.listeningCaption()
            }
            RunLoop.main.add(ticking, forMode: .common)
            clock = ticking
        case .transcribing:
            field.placeholderString = "Writing down what you said…"
            indicator.stringValue = "…"
            indicator.textColor = .secondaryLabelColor
            caption.stringValue = "Recording ended · writing down what you said…"
        case .review:
            field.placeholderString = "Nothing was understood. Type the task, or press Esc."
            indicator.stringValue = "✓"
            indicator.textColor = .systemGreen
            caption.stringValue = "Check the text and correct it if needed · Return runs it · Esc cancels"
        }
    }

    /// Puts dictated text into the field, with the cursor at its end.
    func setText(_ text: String) {
        field.stringValue = text
        field.currentEditor()?.selectedRange = NSRange(location: (text as NSString).length, length: 0)
    }

    var isVisible: Bool { panel.isVisible }

    /// Shows the window in the upper part of the main screen, ready to
    /// type, or listening.
    func show(listening: Bool = false) {
        field.stringValue = ""
        shape(spoken: listening)
        setMode(listening ? .listening : .typing)
        if let screen = NSScreen.main {
            let frame = screen.visibleFrame
            let origin = NSPoint(x: frame.midX - panel.frame.width / 2, y: frame.minY + frame.height * 0.68)
            panel.setFrameOrigin(origin)
        }
        panel.makeKeyAndOrderFront(nil)
        panel.makeFirstResponder(field)
    }

    func hide() {
        clock?.invalidate()
        clock = nil
        panel.orderOut(nil)
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        if selector == #selector(NSResponder.insertNewline(_:)) {
            switch mode {
            case .listening:
                onStopListening?()
                return true
            case .transcribing:
                // The text is on its way; there is nothing to run yet.
                return true
            case .typing, .review:
                break
            }
            let task = text
            hide()
            if !task.isEmpty {
                onSubmit?(task)
            }
            return true
        }
        if selector == #selector(NSResponder.cancelOperation(_:)) {
            onCancel?()
            hide()
            return true
        }
        return false
    }

    /// The user's own typing. Text put in by `setText` does not come here.
    func controlTextDidChange(_ notification: Notification) {
        if mode == .listening {
            onEdit?()
        }
    }
}

/// A small status line at the top of the screen that shows what the agent
/// is doing. It ignores the mouse and is left out of screenshots.
final class StatusOverlay {
    private let panel: NSPanel
    private let label = NSTextField(labelWithString: "")
    private var hideTimer: Timer?

    init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 560, height: 34),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .statusBar
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.sharingType = .none
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]

        let background = roundedBackground(cornerRadius: 10)
        background.frame = NSRect(x: 0, y: 0, width: 560, height: 34)
        background.autoresizingMask = [.width, .height]

        label.frame = NSRect(x: 14, y: 8, width: 532, height: 18)
        label.autoresizingMask = [.width]
        label.font = .systemFont(ofSize: 13, weight: .medium)
        label.lineBreakMode = .byTruncatingTail
        label.alignment = .center
        background.addSubview(label)
        panel.contentView = background
    }

    /// Shows `text`. With `seconds`, the overlay hides itself afterwards.
    func show(_ text: String, for seconds: TimeInterval? = nil) {
        hideTimer?.invalidate()
        hideTimer = nil
        label.stringValue = text
        if let screen = NSScreen.main {
            let frame = screen.visibleFrame
            panel.setFrameOrigin(NSPoint(x: frame.midX - panel.frame.width / 2, y: frame.maxY - panel.frame.height - 8))
        }
        panel.orderFrontRegardless()
        if let seconds {
            hideTimer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
                self?.hide()
            }
        }
    }

    func hide() {
        hideTimer?.invalidate()
        hideTimer = nil
        panel.orderOut(nil)
    }
}
