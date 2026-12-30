import AppKit
import ClawDiveKit

// Started with --frame, this program is not the app: it draws the frame
// around the screen for an engine that runs in a terminal, and nothing else.
if CommandLine.arguments.dropFirst().contains(TakeoverSignal.frameOnlyArgument) {
    FrameOnly.run()
}

// Started with --capture, it takes screenshots for such an engine, without
// the windows of the apps the user keeps private, and nothing else.
if CommandLine.arguments.dropFirst().contains(CaptureWire.argument) {
    CaptureOnly.run()
}

// ClawDive runs in the menu bar, without a Dock icon or a main window.
let application = NSApplication.shared
let delegate = AppDelegate()
application.delegate = delegate
application.setActivationPolicy(.accessory)
application.run()
