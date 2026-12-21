import AppKit
import ClawDiveKit
import SwiftUI

/// What the review window shows: a task worked out from a recording, for
/// the user to correct and confirm before it is kept.
final class TaskReviewModel: ObservableObject {
    @Published var draft = SavedTaskDraft()
    /// The task's apps and sites as typed, separated by commas.
    @Published var appsText = ""
    @Published var sitesText = ""
    @Published var credentialsText = ""
    /// Whether and when the task starts by itself.
    @Published var schedule = ScheduleDraft()
    /// What was sent to the model and what was left out.
    @Published var summary = ""
    @Published var replace = false
    @Published var message = ""
    @Published var failed = false
    @Published var busy = false

    /// Called with the task as the user left it, and whether it may take
    /// the place of one of the same name.
    var onSave: ((SavedTaskDraft, Bool, ScheduleDraft) -> Void)?
    var onDiscard: (() -> Void)?

    func show(_ derived: DerivedTask, model: String) {
        draft = derived.task
        appsText = derived.task.apps.joined(separator: ", ")
        sitesText = derived.task.sites.joined(separator: ", ")
        credentialsText = derived.task.credentials.joined(separator: ", ")
        schedule = ScheduleDraft()
        summary = derived.summary(model: model)
        replace = false
        message = ""
        failed = false
        busy = false
    }

    private static func entries(_ text: String) -> [String] {
        text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    /// The task with the lists as typed.
    var edited: SavedTaskDraft {
        var task = draft
        task.apps = Self.entries(appsText)
        task.sites = Self.entries(sitesText)
        task.credentials = Self.entries(credentialsText)
        return task
    }

    var canSave: Bool {
        !busy && !draft.name.trimmingCharacters(in: .whitespaces).isEmpty
            && draft.steps.contains { !$0.text.trimmingCharacters(in: .whitespaces).isEmpty }
    }

    func text(ofStep index: Int) -> Binding<String> {
        Binding(
            get: { index < self.draft.steps.count ? self.draft.steps[index].text : "" },
            set: { if index < self.draft.steps.count { self.draft.steps[index].text = $0 } })
    }

    func ask(atStep index: Int) -> Binding<Bool> {
        Binding(
            get: { index < self.draft.steps.count && self.draft.steps[index].ask },
            set: { if index < self.draft.steps.count { self.draft.steps[index].ask = $0 } })
    }

    func removeStep(_ index: Int) {
        guard index < draft.steps.count else { return }
        draft.steps.remove(at: index)
    }

    func addStep() {
        draft.steps.append(SavedTaskStep(text: ""))
    }

    func note(_ text: String, failed: Bool = false) {
        message = text
        self.failed = failed
        busy = false
    }
}

struct TaskReviewView: View {
    @ObservedObject var model: TaskReviewModel

    private func hint(_ text: String) -> some View {
        Text(text).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Form {
                Section {
                    TextField("Name", text: $model.draft.name)
                    TextField("What it is for", text: $model.draft.about)
                    hint("The name is how you start it: from the menu, or by giving the name as the task.")
                }
                Section("Steps") {
                    ForEach(Array(model.draft.steps.indices), id: \.self) { index in
                        HStack(alignment: .firstTextBaseline) {
                            Text("\(index + 1).").foregroundStyle(.secondary).frame(width: 24, alignment: .trailing)
                            TextField("", text: model.text(ofStep: index), axis: .vertical).labelsHidden()
                            Toggle("Ask", isOn: model.ask(atStep: index)).toggleStyle(.checkbox)
                            Button {
                                model.removeStep(index)
                            } label: {
                                Image(systemName: "minus.circle")
                            }
                            .buttonStyle(.borderless)
                            .help("Remove this step")
                        }
                    }
                    Button("Add a Step") { model.addStep() }
                    hint("Correct what is wrong and remove what does not belong. The steps are instructions "
                        + "for the model, which looks at the screen as it is on the day: say what to do, not "
                        + "where to click. With Ask ticked, every action of that step is put to you on every run.")
                }
                Section("How it runs") {
                    Picker("Approval", selection: $model.draft.approval) {
                        Text("As I have it set: sending, deleting and the like are asked about").tag("usual")
                        Text("Without questions, except at the steps ticked Ask").tag("none")
                    }
                    TextField("Apps it uses", text: $model.appsText)
                    TextField("Sites it uses", text: $model.sitesText)
                    TextField("Credentials it may fill in", text: $model.credentialsText)
                    hint("Separated by commas. These are allowed for this task on top of your own lists. "
                        + "Without questions, the task is also kept to them: it uses nothing else, since "
                        + "nobody would be asked. A stored credential named here is filled in for this task "
                        + "without a question; any other is asked about, each time. Credentials are stored in "
                        + "Settings, under Privacy.")
                }
                Section("Starting by itself") {
                    Toggle("Start this task by itself", isOn: $model.schedule.enabled)
                    if model.schedule.enabled {
                        TextField("At", text: $model.schedule.times, prompt: Text("08:30, 17:00"))
                        TextField("On", text: $model.schedule.days, prompt: Text("every day, or: mon-fri"))
                        TextField("May start late by (minutes)", value: $model.schedule.lateMinutes, format: .number)
                        hint("ClawDive starts it at those times while the app is running and the screen is "
                            + "unlocked, after a countdown of 20 seconds that you can stop with Esc twice. If "
                            + "the Mac is asleep, locked or busy for longer than the lateness allowed, that start "
                            + "is skipped and you are told. Run a task yourself a few times before you let it "
                            + "start alone, all the more if it runs without questions.")
                    }
                }
                Section {
                    hint(model.summary)
                    Toggle("Replace a saved task of the same name", isOn: $model.replace)
                }
            }
            .formStyle(.grouped)
            Divider()
            HStack {
                Text(model.message)
                    .font(.callout)
                    .foregroundStyle(model.failed ? Color.red : Color.secondary)
                    .lineLimit(3)
                Spacer()
                Button("Discard") { model.onDiscard?() }
                Button("Save Task") {
                    model.busy = true
                    model.onSave?(model.edited, model.replace, model.schedule)
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!model.canSave)
            }
            .padding(12)
        }
        .frame(width: 640, height: 640)
    }
}

/// Owns the review window.
final class TaskReviewWindowController {
    private var window: NSWindow?

    var isVisible: Bool { window?.isVisible == true }

    func show(_ model: TaskReviewModel) {
        if window == nil {
            let window = NSWindow(contentViewController: NSHostingController(rootView: TaskReviewView(model: model)))
            window.title = "Recorded Task"
            window.styleMask = [.titled, .closable, .miniaturizable]
            window.isReleasedWhenClosed = false
            window.center()
            self.window = window
        }
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
    }

    func close() {
        window?.orderOut(nil)
    }
}
