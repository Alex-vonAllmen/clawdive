import AppKit
import ClawDiveKit

/// A window on the record ClawDive keeps of what its tasks did, and a
/// check that the record and the approval log are as they were written.
///
/// Everything in it comes from the engine's own commands, `record list`,
/// `record show`, `record verify` and `approval verify`: the window reads
/// no file itself, so what it shows is what those commands vouch for.
final class AuditWindowController: NSObject {
    private var window: NSWindow?
    private var output: NSTextView?
    private let status = NSTextField(wrappingLabelWithString: "")
    private let taskField = NSTextField()
    private let cli: () -> EngineCLI?

    init(cli: @escaping () -> EngineCLI?) {
        self.cli = cli
        super.init()
    }

    /// Shows the window with the list of recorded tasks.
    func show() {
        if window == nil {
            window = build()
        }
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
        listTasks()
    }

    private func build() -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = "ClawDive Audit Trail"
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 560, height: 320)
        window.center()

        let tasks = NSButton(title: "Recorded Tasks", target: self, action: #selector(listTasks))
        let show = NSButton(title: "Show Task", target: self, action: #selector(showTask))
        let verify = NSButton(title: "Verify", target: self, action: #selector(verify))
        taskField.placeholderString = "the id of a task from the list; empty for the last one"
        taskField.target = self
        taskField.action = #selector(showTask)
        let bar = NSStackView(views: [tasks, taskField, show, verify])
        bar.orientation = .horizontal
        bar.spacing = 8

        status.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        status.textColor = .secondaryLabelColor
        status.isSelectable = true

        let scroll = NSTextView.scrollableTextView()
        scroll.borderType = .bezelBorder
        let text = scroll.documentView as? NSTextView
        text?.isEditable = false
        text?.isSelectable = true
        text?.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
        text?.textContainerInset = NSSize(width: 6, height: 6)
        output = text

        let stack = NSStackView(views: [bar, status, scroll])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        let content = NSView()
        content.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 12),
            stack.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -12),
            stack.topAnchor.constraint(equalTo: content.topAnchor, constant: 12),
            stack.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -12),
            bar.widthAnchor.constraint(equalTo: stack.widthAnchor),
            status.widthAnchor.constraint(equalTo: stack.widthAnchor),
            scroll.widthAnchor.constraint(equalTo: stack.widthAnchor),
            scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 160),
        ])
        window.contentView = content
        return window
    }

    private func say(_ text: String, failed: Bool = false) {
        status.stringValue = text
        status.textColor = failed ? .systemRed : .secondaryLabelColor
    }

    /// Runs engine commands one after another, off the main thread, and
    /// hands over what each printed.
    private func run(_ commands: [[String]], then: @escaping ([EngineCLI.Output]) -> Void) {
        guard let cli = cli() else {
            say("The engine was not found, so the record cannot be read.", failed: true)
            return
        }
        say("Reading…")
        DispatchQueue.global(qos: .userInitiated).async {
            let outputs = commands.map { cli.run($0, timeout: 60) }
            DispatchQueue.main.async { then(outputs) }
        }
    }

    @objc private func listTasks() {
        run([["record", "list", "--last", "200"]]) { [weak self] outputs in
            guard let self, let listed = outputs.first else { return }
            self.output?.string = AuditText.printed(listed)
            if listed.succeeded {
                self.say("One line for each task: when it began, how it ended, who started it, its id and its "
                    + "words. Put an id into the field and choose Show Task to see everything it did.")
            } else {
                self.say("The record could not be read: \(listed.problem)", failed: true)
            }
        }
    }

    @objc private func showTask() {
        let id = taskField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard AuditText.isTaskID(id) else {
            say("A task's id is letters and digits, as in the list of recorded tasks.", failed: true)
            return
        }
        run([id.isEmpty ? ["record", "show"] : ["record", "show", id]]) { [weak self] outputs in
            guard let self, let shown = outputs.first else { return }
            self.output?.string = AuditText.printed(shown)
            if shown.succeeded {
                self.say("Every model call, action, question and result of this task, in order. What a model was "
                    + "sent is recorded by size and fingerprint unless the record is set to keep it in full.")
            } else {
                self.say("That task could not be shown: \(shown.problem)", failed: true)
            }
        }
    }

    @objc private func verify() {
        run([["record", "verify"], ["approval", "verify"]]) { [weak self] outputs in
            guard let self, outputs.count == 2 else { return }
            self.output?.string = "The record of tasks\n\n" + AuditText.printed(outputs[0])
                + "\n\nThe approval log\n\n" + AuditText.printed(outputs[1])
            let verdict = AuditText.verdict(record: outputs[0], approvals: outputs[1])
            self.say(verdict.text, failed: !verdict.intact)
        }
    }
}
