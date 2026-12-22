import Foundation

/// The words of the audit window: what the engine's commands printed, and
/// what a check of the record and the approval log comes to.
public enum AuditText {
    /// What a command printed, with what it said beside it: the engine
    /// names the file it read on its other channel.
    public static func printed(_ output: EngineCLI.Output) -> String {
        let said = output.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        let printed = output.stdout.trimmingCharacters(in: .newlines)
        return [said, printed].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    /// Whether `text` can be the id of a recorded task, or its beginning.
    /// Empty stands for the last task. An id goes to the engine as an
    /// argument, so nothing else is passed on.
    public static func isTaskID(_ text: String) -> Bool {
        text.count <= 64 && text.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) }
    }

    /// What the two checks come to, in a sentence. Each command ends
    /// without an error only if what it checked is as it was written.
    public static func verdict(record: EngineCLI.Output, approvals: EngineCLI.Output) -> (text: String, intact: Bool) {
        switch (record.succeeded, approvals.succeeded) {
        case (true, true):
            return ("Both the record of tasks and the approval log are as they were written.", true)
        case (false, true):
            return ("The record of tasks is not as it was written, or could not be checked. See below.", false)
        case (true, false):
            return ("The approval log is not as it was written, or could not be checked. See below.", false)
        case (false, false):
            return ("Neither the record of tasks nor the approval log checked out. See below.", false)
        }
    }
}
