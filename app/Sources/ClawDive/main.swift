import AppKit

// ClawDive runs in the menu bar, without a Dock icon or a main window.
let application = NSApplication.shared
let delegate = AppDelegate()
application.delegate = delegate
application.setActivationPolicy(.accessory)
application.run()
