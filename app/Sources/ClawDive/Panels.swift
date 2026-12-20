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
        // A task is often longer than one line: the text wraps, and the
        // window grows downwards with it.
        field.usesSingleLineMode = false
        field.lineBreakMode = .byWordWrapping
        field.maximumNumberOfLines = Self.mostLines
        field.cell?.wraps = true
        field.cell?.isScrollable = false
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

    /// How many lines of a task the window shows before the text scrolls.
    private static let mostLines = 8
    private static let oneLine: CGFloat = 32

    /// Gives the window its shape: the field for a typed task, and a
    /// second, smaller line below it for a spoken one.
    private func shape(spoken: Bool) {
        self.spoken = spoken
        caption.isHidden = !spoken
        fit()
    }

    /// Makes the window as tall as its text needs, up to a few lines. Its
    /// top edge stays where it is and it grows downwards, so the first
    /// line does not move while the user types or speaks.
    private func fit() {
        let width = field.frame.width
        var textHeight = Self.oneLine
        if !field.stringValue.isEmpty, let font = field.font {
            let bounds = (field.stringValue as NSString).boundingRect(
                with: NSSize(width: width - 6, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
            let line = NSLayoutManager().defaultLineHeight(for: font)
            textHeight = min(max(ceil(bounds.height) + 6, Self.oneLine), ceil(line) * CGFloat(Self.mostLines) + 6)
        }
        let below: CGFloat = spoken ? 38 : 14
        let height = below + textHeight + 14
        var frame = panel.frame
        guard abs(frame.height - height) > 0.5 || abs(field.frame.height - textHeight) > 0.5
            || abs(field.frame.minY - below) > 0.5
        else { return }
        frame.origin.y += frame.height - height
        frame.size.height = height
        panel.setFrame(frame, display: true)
        field.frame = NSRect(x: 20, y: below, width: width, height: textHeight)
        indicator.frame = NSRect(x: 596, y: below + textHeight - 30, width: 28, height: 28)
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
            field.placeholderString = "Nothing was understood. Type the task."
            indicator.stringValue = "✓"
            indicator.textColor = .systemGreen
            caption.stringValue = "Check the text and correct it if needed · Return runs it · Esc cancels"
        }
    }

    /// Puts dictated text into the field, with the cursor at its end.
    func setText(_ text: String) {
        field.stringValue = text
        fit()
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
        fit()
        if mode == .listening {
            onEdit?()
        }
    }
}

/// The status panel at the top of the screen that shows what the agent is
/// doing. It ignores the mouse and is left out of screenshots.
///
/// A message has a first line that says what is happening and, where there
/// is more to say, further text below it. The panel grows to fit: nothing
/// is cut off at the end of a line, and long text wraps over a few lines.
/// An icon in front shows the kind of message at a glance.
final class StatusOverlay {
    enum Kind {
        /// The agent is doing something.
        case working
        /// Something the user should know: what was kept back, what is waited for.
        case notice
        /// The agent waits for the user.
        case paused
        /// The task ended as asked.
        case done
        /// Something did not work.
        case problem

        var symbol: String {
            switch self {
            case .working: return "cursorarrow.motionlines"
            case .notice: return "info.circle.fill"
            case .paused: return "pause.circle.fill"
            case .done: return "checkmark.circle.fill"
            case .problem: return "exclamationmark.triangle.fill"
            }
        }

        var tint: NSColor {
            switch self {
            case .working: return .controlAccentColor
            case .notice: return .secondaryLabelColor
            case .paused: return .systemYellow
            case .done: return .systemGreen
            case .problem: return .systemOrange
            }
        }
    }

    private let panel: NSPanel
    private let icon = NSImageView()
    private let title = NSTextField(wrappingLabelWithString: "")
    private let detail = NSTextField(wrappingLabelWithString: "")
    private var hideTimer: Timer?

    /// The space around the text, and the room the icon takes.
    private static let padding: CGFloat = 12
    private static let iconSize: CGFloat = 20
    private static let titleFont = NSFont.systemFont(ofSize: 13, weight: .semibold)
    private static let detailFont = NSFont.systemFont(ofSize: 12)
    private static let titleLines = 3
    private static let detailLines = 5

    init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 560, height: 40),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .statusBar
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.sharingType = .none
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]

        let background = roundedBackground(cornerRadius: 12)
        background.frame = NSRect(x: 0, y: 0, width: 560, height: 40)
        background.autoresizingMask = [.width, .height]

        icon.imageScaling = .scaleProportionallyUpOrDown
        background.addSubview(icon)

        title.font = Self.titleFont
        title.maximumNumberOfLines = Self.titleLines
        title.lineBreakMode = .byWordWrapping
        title.cell?.truncatesLastVisibleLine = true
        background.addSubview(title)

        detail.font = Self.detailFont
        detail.textColor = .secondaryLabelColor
        detail.maximumNumberOfLines = Self.detailLines
        detail.lineBreakMode = .byWordWrapping
        detail.cell?.truncatesLastVisibleLine = true
        background.addSubview(detail)
        panel.contentView = background
    }

    /// How much room `text` needs in `font` when it may be `width` wide and
    /// at most `lines` lines long.
    private static func size(of text: String, font: NSFont, width: CGFloat, lines: Int) -> NSSize {
        guard !text.isEmpty else { return .zero }
        let bounds = (text as NSString).boundingRect(
            with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
        let line = NSLayoutManager().defaultLineHeight(for: font)
        return NSSize(width: ceil(bounds.width) + 4, height: min(ceil(bounds.height), ceil(line) * CGFloat(lines)))
    }

    /// Shows a message. `title` says what is happening; `detail` is the rest,
    /// if there is more. With `seconds`, the panel hides itself afterwards.
    func show(_ title: String, detail: String = "", kind: Kind = .notice, for seconds: TimeInterval? = nil) {
        hideTimer?.invalidate()
        hideTimer = nil

        let screen = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1280, height: 800)
        let beside = Self.padding + Self.iconSize + 10
        // As wide as the text wants, between a width that does not jump
        // about for short messages and most of the screen.
        let widest = min(820, screen.width - 80) - beside - Self.padding
        let wanted = max(
            Self.size(of: title, font: Self.titleFont, width: .greatestFiniteMagnitude, lines: 1).width,
            Self.size(of: detail, font: Self.detailFont, width: .greatestFiniteMagnitude, lines: 1).width)
        let textWidth = min(max(wanted, 380), widest)
        let titleSize = Self.size(of: title, font: Self.titleFont, width: textWidth, lines: Self.titleLines)
        let detailSize = Self.size(of: detail, font: Self.detailFont, width: textWidth, lines: Self.detailLines)
        let gap: CGFloat = detail.isEmpty || title.isEmpty ? 0 : 3
        let textHeight = max(titleSize.height + gap + detailSize.height, Self.iconSize)
        let size = NSSize(width: beside + textWidth + Self.padding, height: textHeight + 2 * Self.padding)

        self.title.stringValue = title
        self.detail.stringValue = detail
        self.detail.isHidden = detail.isEmpty
        icon.image = NSImage(systemSymbolName: kind.symbol, accessibilityDescription: nil)
        icon.contentTintColor = kind.tint

        panel.setFrame(
            NSRect(x: screen.midX - size.width / 2, y: screen.maxY - size.height - 8, width: size.width, height: size.height),
            display: true)
        // From the top down: the first line, then the rest. The icon sits
        // beside the first line.
        let top = size.height - Self.padding
        self.title.frame = NSRect(x: beside, y: top - titleSize.height, width: textWidth, height: titleSize.height)
        self.detail.frame = NSRect(
            x: beside, y: top - titleSize.height - gap - detailSize.height, width: textWidth, height: detailSize.height)
        icon.frame = NSRect(x: Self.padding, y: top - Self.iconSize + 1, width: Self.iconSize, height: Self.iconSize)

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
