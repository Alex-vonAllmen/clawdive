import CoreGraphics
import Foundation

/// What a task is doing with the screen, as far as a person at the Mac
/// needs to know.
public enum ScreenUse: Equatable {
    /// Nothing: no task, or one that has only run commands so far.
    case none
    /// A task is looking at the screen or acting on it.
    case working
    /// A task that has the screen is waiting for the user: for an answer to
    /// a prompt, or because they took the mouse.
    case waiting
}

/// When the frame around the screen is shown, and where it goes.
///
/// The frame says that the screen has been taken over. A task that only
/// runs command-line tools has not taken it, so the frame comes up with
/// the first thing that touches the screen, not with the task.
public enum TakeoverSignal {
    /// What the frame shows after a message from the engine, given what it
    /// showed before.
    public static func after(_ message: JSONObject, showing: ScreenUse) -> ScreenUse {
        switch message["type"] as? String {
        // The screen is looked at or acted on.
        case "capture", "perform", "tree":
            return .working
        case "step":
            // A script drives apps too, though it runs in the engine.
            let action = message["action"] as? String ?? ""
            return action.hasPrefix("run applescript") ? .working : showing
        // The user is asked. A task that has not touched the screen has
        // nothing to hold on to.
        case "confirm", "ask":
            return showing == .none ? .none : .waiting
        case "info":
            let text = message["text"] as? String ?? ""
            return text.hasPrefix("paused") && showing != .none ? .waiting : showing
        case "finished", "fatal":
            return .none
        default:
            return showing
        }
    }

    /// The argument that makes the app's program draw the frame and
    /// nothing else, for an engine that runs in a terminal.
    public static let frameOnlyArgument = "--frame"

    /// What such an engine asks the frame to show, by the word it writes:
    /// `working`, `waiting` or `none`. `nil` for anything else, which is
    /// left unanswered.
    public static func use(named word: String) -> ScreenUse? {
        switch word.trimmingCharacters(in: .whitespacesAndNewlines) {
        case "working": return .working
        case "waiting": return .waiting
        case "none": return ScreenUse.none
        default: return nil
        }
    }

    /// The four strips of the frame along the edges of `screen`, each
    /// `thickness` wide: top, bottom, left, right, in the coordinates the
    /// screen's own frame is given in (origin at the bottom left).
    ///
    /// Strips, not one window over the whole screen: a window that covers
    /// everything would sit over every button the engine asks about.
    public static func strips(around screen: CGRect, thickness: CGFloat) -> [CGRect] {
        let wide = min(thickness, screen.height / 2, screen.width / 2)
        guard wide > 0 else { return [] }
        return [
            CGRect(x: screen.minX, y: screen.maxY - wide, width: screen.width, height: wide),
            CGRect(x: screen.minX, y: screen.minY, width: screen.width, height: wide),
            CGRect(x: screen.minX, y: screen.minY, width: wide, height: screen.height),
            CGRect(x: screen.maxX - wide, y: screen.minY, width: wide, height: screen.height),
        ]
    }
}
