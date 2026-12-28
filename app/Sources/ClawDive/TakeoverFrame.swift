import AppKit
import ClawDiveKit
import QuartzCore

/// A glowing frame around the main screen for as long as a task has it.
///
/// It is there for whoever sits at the Mac: a pointer that moves by itself
/// and keys that type by themselves should not be a surprise, and it
/// should be plain when they have stopped. It pulses while the task works
/// and is steady and dim while the task waits for the user.
///
/// The frame is four thin windows along the screen's edges. They let every
/// click through, are never part of a screenshot, and follow the user to
/// every Space and over full-screen apps.
final class TakeoverFrame: NSObject {
    /// Whether the user wants the frame at all.
    var enabled = true {
        didSet { if !enabled { show(.none) } }
    }

    private(set) var shown: ScreenUse = .none
    private var panels: [NSPanel] = []
    private var glows: [CAGradientLayer] = []

    private static let thickness: CGFloat = 14
    private static let color = NSColor.systemOrange

    override init() {
        super.init()
        // A display that is plugged in, or a changed resolution, moves the
        // edges the frame sits on.
        NotificationCenter.default.addObserver(
            self, selector: #selector(screensChanged),
            name: NSApplication.didChangeScreenParametersNotification, object: nil)
    }

    deinit {
        NotificationCenter.default.removeObserver(self)
    }

    @objc private func screensChanged() {
        guard shown != .none else { return }
        let use = shown
        takeDown()
        show(use)
    }

    /// Shows the frame for `use`, or takes it down for `.none`.
    func show(_ use: ScreenUse) {
        let use = enabled ? use : .none
        guard use != shown else { return }
        shown = use
        if use == .none {
            takeDown()
            return
        }
        if panels.isEmpty { build() }
        style(use)
    }

    private func takeDown() {
        panels.forEach { $0.orderOut(nil) }
        panels = []
        glows = []
        shown = .none
    }

    private func build() {
        // The first screen is the main display, the one ClawDive works on.
        guard let screen = NSScreen.screens.first else { return }
        let strips = TakeoverSignal.strips(around: screen.frame, thickness: Self.thickness)
        // From the screen's edge inwards, for each strip in turn: top,
        // bottom, left, right.
        let inwards: [(CGPoint, CGPoint)] = [
            (CGPoint(x: 0.5, y: 1), CGPoint(x: 0.5, y: 0)),
            (CGPoint(x: 0.5, y: 0), CGPoint(x: 0.5, y: 1)),
            (CGPoint(x: 0, y: 0.5), CGPoint(x: 1, y: 0.5)),
            (CGPoint(x: 1, y: 0.5), CGPoint(x: 0, y: 0.5)),
        ]
        for (strip, direction) in zip(strips, inwards) {
            let panel = NSPanel(
                contentRect: strip, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            panel.isOpaque = false
            panel.backgroundColor = .clear
            panel.hasShadow = false
            panel.level = .statusBar
            panel.ignoresMouseEvents = true
            panel.hidesOnDeactivate = false
            panel.sharingType = .none
            panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]

            let view = NSView(frame: NSRect(origin: .zero, size: strip.size))
            view.wantsLayer = true
            let glow = CAGradientLayer()
            glow.frame = view.bounds
            glow.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
            glow.colors = [
                Self.color.cgColor,
                Self.color.withAlphaComponent(0.55).cgColor,
                Self.color.withAlphaComponent(0).cgColor,
            ]
            glow.locations = [0, 0.3, 1]
            glow.startPoint = direction.0
            glow.endPoint = direction.1
            view.layer?.addSublayer(glow)
            panel.contentView = view
            panel.setFrame(strip, display: true)
            panel.orderFrontRegardless()
            panels.append(panel)
            glows.append(glow)
        }
    }

    private func style(_ use: ScreenUse) {
        let still = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        for glow in glows {
            glow.removeAnimation(forKey: "pulse")
            if use == .working, !still {
                glow.opacity = 1
                let pulse = CABasicAnimation(keyPath: "opacity")
                pulse.fromValue = 1.0
                pulse.toValue = 0.45
                pulse.duration = 1.1
                pulse.autoreverses = true
                pulse.repeatCount = .infinity
                pulse.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                glow.add(pulse, forKey: "pulse")
            } else {
                glow.opacity = use == .working ? 1 : 0.4
            }
        }
    }
}

/// The frame and nothing else, for an engine that runs in a terminal and
/// has no window of its own to draw with.
///
/// The engine starts this program with `--frame` and writes what the frame
/// is to show on its standard input, a word a line. When the input closes,
/// because the task is over or the engine is gone, the frame goes and the
/// program ends: a frame must not outlive what it stands for.
enum FrameOnly {
    static func run() -> Never {
        let application = NSApplication.shared
        application.setActivationPolicy(.accessory)
        let frame = TakeoverFrame()
        let reader = Thread {
            while let line = readLine() {
                guard let use = TakeoverSignal.use(named: line) else { continue }
                DispatchQueue.main.async { frame.show(use) }
            }
            DispatchQueue.main.async {
                frame.show(.none)
                exit(0)
            }
        }
        reader.start()
        application.run()
        exit(0)
    }
}
