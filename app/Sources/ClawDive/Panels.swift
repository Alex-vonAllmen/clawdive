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
    private(set) var mode = Mode.typing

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
        panel.contentView = background
    }

    /// Says what the window is doing: the placeholder explains it, and a
    /// dot shows an open microphone.
    func setMode(_ mode: Mode) {
        self.mode = mode
        switch mode {
        case .typing:
            field.placeholderString = "What should ClawDive do?"
            indicator.stringValue = ""
        case .listening:
            field.placeholderString = "Listening… say the task, then press Return"
            indicator.stringValue = "●"
            indicator.textColor = .systemRed
        case .transcribing:
            field.placeholderString = "Writing down what you said…"
            indicator.stringValue = "…"
            indicator.textColor = .secondaryLabelColor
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
            case .typing:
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
