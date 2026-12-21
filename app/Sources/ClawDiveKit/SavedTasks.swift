import Foundation

/// One step of a saved task.
public struct SavedTaskStep: Equatable {
    /// What to do, as a sentence.
    public var text: String
    /// Every action of this step is put to the user, on every run.
    public var ask: Bool

    public init(text: String, ask: Bool = false) {
        self.text = text
        self.ask = ask
    }
}

/// A saved task as the engine describes it and takes it back: a name and
/// steps, to be carried out again. The engine keeps them; this is what the
/// app shows of one for the user to review.
public struct SavedTaskDraft: Equatable {
    public var name = ""
    public var about = ""
    /// "usual": the approval gate as configured. "none": no questions, and
    /// then only the task's own apps and sites and the user's lists.
    public var approval = "usual"
    public var apps: [String] = []
    public var sites: [String] = []
    /// Stored credentials the task may have filled in without a question.
    public var credentials: [String] = []
    public var steps: [SavedTaskStep] = []
    /// Where it came from and when, as the engine noted it.
    public var source = ""
    public var made = ""
    /// When it starts by itself, in words, if it has a schedule. Read
    /// from the engine and not handed back: a schedule is set with the
    /// engine's own command.
    public var scheduleText = ""

    public init() {}

    /// Reads a task from the engine's JSON. `nil` if it is not one.
    public init?(json: JSONObject) {
        guard let name = json["name"] as? String, let steps = json["steps"] as? [JSONObject] else { return nil }
        self.name = name
        about = json["about"] as? String ?? ""
        approval = (json["approval"] as? String) == "none" ? "none" : "usual"
        apps = json["apps"] as? [String] ?? []
        sites = json["sites"] as? [String] ?? []
        credentials = json["credentials"] as? [String] ?? []
        source = json["source"] as? String ?? ""
        made = json["made"] as? String ?? ""
        scheduleText = json["schedule_text"] as? String ?? ""
        self.steps = steps.compactMap { step in
            guard let text = step["text"] as? String else { return nil }
            return SavedTaskStep(text: text, ask: (step["ask"] as? NSNumber)?.boolValue ?? false)
        }
    }

    /// The task as the engine's `task save` reads it. Steps left empty are
    /// dropped, and so are blank entries in the lists.
    public var json: JSONObject {
        let kept = { (items: [String]) in
            items.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        }
        var object: JSONObject = [
            "name": name.trimmingCharacters(in: .whitespacesAndNewlines),
            "about": about.trimmingCharacters(in: .whitespacesAndNewlines),
            "approval": approval == "none" ? "none" : "usual",
            "apps": kept(apps),
            "sites": kept(sites),
            "steps": steps
                .map { SavedTaskStep(text: $0.text.trimmingCharacters(in: .whitespacesAndNewlines), ask: $0.ask) }
                .filter { !$0.text.isEmpty }
                .map { step -> JSONObject in step.ask ? ["text": step.text, "ask": true] : ["text": step.text] },
        ]
        let named = kept(credentials).map { $0.lowercased() }
        if !named.isEmpty { object["credentials"] = named }
        if !source.isEmpty { object["source"] = source }
        if !made.isEmpty { object["made"] = made }
        return object
    }

    /// The task as text for the engine's standard input.
    public var encoded: String? {
        guard let data = try? JSONSerialization.data(withJSONObject: json, options: [.sortedKeys]) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }
}

/// What the engine made of a recording.
public struct DerivedTask: Equatable {
    public let task: SavedTaskDraft
    /// How many frames the recording had, and how many pictures of them
    /// were sent to the model.
    public let frames: Int
    public let pictures: Int
    /// The places the person only looked at, which were left out.
    public let passed: [String]

    /// Reads the output of `task derive --json`. `nil` if it is not that.
    public init?(output: String) {
        guard let object = (try? JSONSerialization.jsonObject(with: Data(output.utf8))) as? JSONObject,
              let described = object["task"] as? JSONObject, let task = SavedTaskDraft(json: described)
        else { return nil }
        self.task = task
        frames = (object["frames"] as? NSNumber)?.intValue ?? 0
        pictures = (object["pictures"] as? NSNumber)?.intValue ?? 0
        passed = object["passed"] as? [String] ?? []
    }

    /// What was sent and what was left out, in a sentence or two.
    public func summary(model: String) -> String {
        var text = "\(pictures) of the recording's \(frames) pictures were sent to \(model) to work out these steps."
        if !passed.isEmpty {
            text += " Left out, because you only looked there: \(passed.joined(separator: ", "))."
        }
        return text
    }
}

/// The saved tasks, as the engine lists them.
public struct SavedTaskList: Equatable {
    public let tasks: [SavedTaskDraft]
    /// The folder they are kept in.
    public let folder: String
    /// Files in it that are not usable tasks, with what is wrong.
    public let unreadable: [String]

    /// Reads the output of `task list --json`. `nil` if it is not that.
    public init?(output: String) {
        guard let object = (try? JSONSerialization.jsonObject(with: Data(output.utf8))) as? JSONObject,
              let tasks = object["tasks"] as? [JSONObject]
        else { return nil }
        self.tasks = tasks.compactMap(SavedTaskDraft.init(json:))
        folder = object["folder"] as? String ?? ""
        unreadable = object["unreadable"] as? [String] ?? []
    }
}
