import AppKit
import ClawDiveKit

/// Screenshots and nothing else, for an engine that runs in a terminal.
///
/// Such an engine has only `screencapture`, which shows whatever is on the
/// screen, so it has to black out the whole rectangle of a private app's
/// window, also where another window lies over it. This program takes the
/// screenshot as the app does, without those windows. The engine starts it
/// with `--capture` and asks on its standard input; see `CaptureWire`.
///
/// It asks macOS for nothing. If the screen may not be recorded it says so
/// and ends, and the engine goes on as before. When its input closes,
/// because the task is over or the engine is gone, it ends.
enum CaptureOnly {
    /// One screenshot's outcome, carried from the task that takes it to
    /// the thread that waits for it.
    private final class Outcome: @unchecked Sendable {
        var result: Result<Capture, Error>?
    }

    private static func take(withoutApps names: [String]) -> Result<Capture, Error> {
        let done = DispatchSemaphore(value: 0)
        let outcome = Outcome()
        Task.detached {
            do {
                outcome.result = .success(try await ScreenCapture.captureMainDisplay(withoutApps: names))
            } catch {
                outcome.result = .failure(error)
            }
            done.signal()
        }
        done.wait()
        return outcome.result ?? .failure(CaptureError.noDisplay)
    }

    static func run() -> Never {
        let application = NSApplication.shared
        // No Dock icon, no menu bar, no window: it only takes pictures.
        application.setActivationPolicy(.prohibited)
        let reader = Thread {
            let output = FileHandle.standardOutput
            let say = { (line: String) in output.write(Data((line + "\n").utf8)) }
            guard ScreenCapture.isPermitted else {
                say(CaptureWire.unpermitted)
                exit(0)
            }
            say(CaptureWire.ready)
            while let line = readLine() {
                guard let names = CaptureWire.names(fromRequest: line) else {
                    say(CaptureWire.failure("the request was not understood"))
                    continue
                }
                switch take(withoutApps: names) {
                case .success(let capture):
                    say(CaptureWire.header(
                        screenWidth: capture.screenWidth, screenHeight: capture.screenHeight,
                        bytes: capture.jpeg.count))
                    output.write(capture.jpeg)
                case .failure(let error):
                    say(CaptureWire.failure(error.localizedDescription))
                }
            }
            exit(0)
        }
        reader.start()
        application.run()
        exit(0)
    }
}
