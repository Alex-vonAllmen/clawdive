import AppKit
import ClawDiveKit
import SwiftUI
import UniformTypeIdentifiers

/// The tabs of the settings window.
enum SettingsTab: Hashable {
    case general, models, tools, approval, lists, privacy
}

/// What the settings window shows and edits.
///
/// The window never reads or writes the config file itself. It asks the
/// engine for the settings and hands changes back to it, so every change
/// passes the engine's own checks, and the file keeps its comments.
final class SettingsModel: ObservableObject {
    @Published var draft = SettingsSnapshot()
    @Published var saved = SettingsSnapshot()
    @Published var tools: [ToolInfo] = []
    @Published var savedTools: [ToolInfo] = []
    /// The user's own patterns as typed, one per line.
    @Published var patternsText = ""
    /// The apps that can be kept out of screenshots, each switched on or
    /// off. The ones switched off are remembered by this app, not written
    /// to the config file.
    @Published var privateRows: [PrivateAppRow] = []
    /// The apps on the user's lists, each with what ClawDive may do in it.
    @Published var appRows: [AppRightRow] = []
    /// The lists of sites as typed, one entry per line, by the setting
    /// each belongs to.
    @Published var listText: [String: String] = [:]
    /// The icons of the apps shown, by where the app is.
    private var icons: [String: NSImage] = [:]
    /// Where the apps the user switched off under Privacy are remembered.
    private static let privateOffKey = "privateAppsSwitchedOff"
    /// The stored credentials, without their passwords, and one being added.
    @Published var credentials: [StoredCredential] = []
    @Published var newCredentialName = ""
    @Published var newCredentialPlace = ""
    @Published var newCredentialIsApp = false
    @Published var newCredentialUser = ""
    /// Typed, handed to the engine once, and cleared. Never read back.
    @Published var newCredentialPassword = ""
    @Published var credentialNote = ""
    @Published var credentialFailed = false
    /// A new API key. Never read back from the file, only written to it.
    @Published var apiKey = ""
    /// A key for the voice model, typed and not yet saved.
    @Published var voiceApiKey = ""
    @Published var message = ""
    @Published var failed = false
    @Published var busy = false
    @Published var tab = SettingsTab.general
    /// Whether the window opened by itself to ask about tools.
    @Published var offeringTools = false
    /// Whether the next key press is taken as the new shortcut.
    @Published var recordingShortcut = false
    /// Why the last key press could not be a shortcut, if it could not.
    @Published var shortcutNote = ""
    private var shortcutMonitor: Any?
    /// The version of the app in use, as the engine reports it.
    @Published var version = ""
    /// What the last look for a newer release found, in a line.
    @Published var updateNote = ""
    /// Called when the user asks to look for a newer release now.
    var onCheckForUpdates: (() -> Void)?

    /// Called after a successful save, so that the app can restart the
    /// engine with the new settings.
    var onSaved: (() -> Void)?

    private let cli: () -> EngineCLI?
    private let envFile: URL
    /// What each key produces with nothing held, on the keyboard in use.
    private let keys: [UInt16: Character]

    init(cli: @escaping () -> EngineCLI?, envFile: URL, layout: [Character: KeyStroke]) {
        self.cli = cli
        self.envFile = envFile
        self.keys = KeyMap.unshifted(in: layout)
    }

    private var typedPatterns: [String] {
        patternsText.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }

    /// The settings that are lists of sites, with where each is kept in a
    /// snapshot.
    private static let lists: [(String, WritableKeyPath<SettingsSnapshot, [String]>)] = [
        ("sites.allow", \.sitesAllow), ("sites.block", \.sitesBlock)
    ]

    /// The lists of apps, with the right each stands for.
    private static let appLists: [(String, WritableKeyPath<SettingsSnapshot, [String]>)] = [
        ("full", \.appsFull), ("read", \.appsRead), ("never", \.appsNever)
    ]

    /// The entries typed for one of those lists.
    private func typedList(_ setting: String) -> [String] {
        (listText[setting] ?? "").split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }

    /// Shows the lists of `snapshot`: the sites in the text boxes, the
    /// apps as rows.
    private func showLists(of snapshot: SettingsSnapshot) {
        for (setting, list) in Self.lists {
            listText[setting] = snapshot[keyPath: list].joined(separator: "\n")
        }
        appRows = AppRows.rights(full: snapshot.appsFull, read: snapshot.appsRead, never: snapshot.appsNever)
        privateRows = AppRows.privateRows(listed: snapshot.privateApps, off: rememberedOff)
    }

    // MARK: Apps

    /// The apps the user switched off under Privacy and did not remove.
    private var rememberedOff: [String] {
        UserDefaults.standard.stringArray(forKey: Self.privateOffKey) ?? []
    }

    /// The picture shown beside an app.
    func icon(of app: AppEntry) -> NSImage {
        if app.path.isEmpty {
            return NSImage(systemSymbolName: "app.dashed", accessibilityDescription: "an app not found on this Mac")
                ?? NSImage()
        }
        if let known = icons[app.path] { return known }
        let icon = NSWorkspace.shared.icon(forFile: app.path)
        icons[app.path] = icon
        return icon
    }

    /// Has the user choose apps in a file panel. Nothing is changed by it.
    private func chooseApps(_ message: String) -> [InstalledApp] {
        let panel = NSOpenPanel()
        panel.message = message
        panel.prompt = "Add"
        panel.directoryURL = URL(fileURLWithPath: "/Applications")
        panel.allowedContentTypes = [.applicationBundle]
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.treatsFilePackagesAsDirectories = false
        guard panel.runModal() == .OK else { return [] }
        return panel.urls.compactMap(InstalledApps.at)
    }

    /// Adds apps the user chooses to the list of apps, for everything.
    func addApps() {
        for app in chooseApps("Choose the apps ClawDive may use. What it may do in each is set in the list.") {
            appRows = AppRows.adding(app, right: "full", to: appRows)
        }
    }

    func removeApp(_ id: String) {
        appRows.removeAll { $0.id == id }
    }

    /// What ClawDive may do in the app of one row, for its control.
    func right(of id: String) -> Binding<String> {
        Binding(
            get: { self.appRows.first { $0.id == id }?.right ?? "full" },
            set: { right in
                if let index = self.appRows.firstIndex(where: { $0.id == id }) {
                    self.appRows[index].right = right
                }
            })
    }

    /// Adds apps the user chooses to those kept out of screenshots.
    func addPrivateApps() {
        for app in chooseApps("Choose the apps to keep out of screenshots.") {
            privateRows = AppRows.adding(app, to: privateRows)
        }
    }

    func removePrivateApp(_ id: String) {
        privateRows.removeAll { $0.id == id }
    }

    /// Whether the app of one row is kept out of screenshots, for its switch.
    func isPrivate(_ id: String) -> Binding<Bool> {
        Binding(
            get: { self.privateRows.first { $0.id == id }?.on ?? false },
            set: { on in
                if let index = self.privateRows.firstIndex(where: { $0.id == id }) {
                    self.privateRows[index].on = on
                }
            })
    }

    /// Whether the rows of apps differ from what is saved.
    private var appsChanged: Bool {
        Self.appLists.contains { !AppRows.same(AppRows.entries(appRows, right: $0.0), saved[keyPath: $0.1]) }
            || !AppRows.same(AppRows.entries(privateRows, on: true), saved.privateApps)
            || !AppRows.same(AppRows.entries(privateRows, on: false), savedOff)
    }

    /// The apps shown switched off when nothing has been changed: those
    /// remembered that the saved list does not have.
    private var savedOff: [String] {
        let rows = AppRows.privateRows(listed: saved.privateApps, off: rememberedOff) { entry in
            AppEntry(entry: entry, name: entry, path: "", byIdentifier: false)
        }
        return AppRows.entries(rows, on: false)
    }

    /// The text box of one of those lists.
    func listBinding(_ setting: String) -> Binding<String> {
        Binding(get: { self.listText[setting] ?? "" }, set: { self.listText[setting] = $0 })
    }

    /// Asks the engine for the stored credentials.
    func loadCredentials() {
        guard let cli = cli() else { return }
        DispatchQueue.global(qos: .userInitiated).async {
            let listed = cli.run(["credential", "list", "--json"])
            let credentials = listed.succeeded ? StoredCredential.list(output: listed.stdout) : nil
            DispatchQueue.main.async {
                if let credentials {
                    self.credentials = credentials
                } else {
                    self.credentialNote = "The stored credentials could not be read: \(listed.problem)"
                    self.credentialFailed = true
                }
            }
        }
    }

    var canAddCredential: Bool {
        !busy && !newCredentialName.trimmingCharacters(in: .whitespaces).isEmpty
            && !newCredentialPlace.trimmingCharacters(in: .whitespaces).isEmpty && !newCredentialPassword.isEmpty
    }

    /// Hands the new credential to the engine, the password on its
    /// standard input, and forgets the password here.
    func addCredential() {
        guard let cli = cli() else { return }
        let arguments = StoredCredential.addArguments(
            name: newCredentialName, place: newCredentialPlace, isApp: newCredentialIsApp, username: newCredentialUser)
        let password = newCredentialPassword
        newCredentialPassword = ""
        busy = true
        DispatchQueue.global(qos: .userInitiated).async {
            let added = cli.run(arguments, input: password + "\n")
            DispatchQueue.main.async {
                self.busy = false
                self.credentialFailed = !added.succeeded
                if added.succeeded {
                    self.credentialNote = "Stored. The password is in the Keychain."
                    self.newCredentialName = ""
                    self.newCredentialPlace = ""
                    self.newCredentialUser = ""
                    self.loadCredentials()
                } else {
                    self.credentialNote = added.problem
                }
            }
        }
    }

    func removeCredential(_ name: String) {
        guard let cli = cli() else { return }
        busy = true
        DispatchQueue.global(qos: .userInitiated).async {
            let removed = cli.run(["credential", "remove", "--", name])
            DispatchQueue.main.async {
                self.busy = false
                self.credentialFailed = !removed.succeeded
                self.credentialNote = removed.succeeded ? "Removed \(name) and its password." : removed.problem
                self.loadCredentials()
            }
        }
    }

    var changed: Bool {
        draft != saved || tools != savedTools || !apiKey.isEmpty || !voiceApiKey.isEmpty
            || typedPatterns != saved.patterns
            || appsChanged
            || Self.lists.contains { typedList($0.0) != saved[keyPath: $0.1] }
    }

    private func note(_ text: String, failed: Bool = false) {
        message = text
        self.failed = failed
    }

    /// Reads the settings and the tools from the engine.
    func load(keepingMessage: Bool = false) {
        guard let cli = cli() else {
            note("The engine was not found, so the settings cannot be read.", failed: true)
            return
        }
        busy = true
        DispatchQueue.global(qos: .userInitiated).async {
            let described = cli.run(["config", "--json"])
            let listed = cli.run(["tools", "--json"])
            let clean = { (text: String) in text.trimmingCharacters(in: .whitespacesAndNewlines) }
            let snapshot = Wire.decode(clean(described.stdout)).flatMap(SettingsSnapshot.init(json:))
            let tools = Wire.decode(clean(listed.stdout)).map(ToolInfo.list(json:)) ?? []
            DispatchQueue.main.async {
                self.busy = false
                guard let snapshot else {
                    self.note("The settings could not be read: \(described.problem)", failed: true)
                    return
                }
                self.saved = snapshot
                self.draft = snapshot
                self.tools = tools
                self.savedTools = tools
                self.patternsText = snapshot.patterns.joined(separator: "\n")
                self.showLists(of: snapshot)
                self.loadCredentials()
                self.apiKey = ""
                self.voiceApiKey = ""
                if let problem = snapshot.problem {
                    self.note("These settings cannot be used yet: \(problem)", failed: true)
                } else if !keepingMessage {
                    self.note("")
                }
            }
        }
    }

    // MARK: The shortcut

    /// Takes the next key press in this window as the new shortcut. The
    /// press is swallowed, so that it does nothing else.
    func recordShortcut() {
        guard !recordingShortcut else {
            stopRecording()
            return
        }
        recordingShortcut = true
        shortcutNote = ""
        shortcutMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self else { return event }
            // Escape, with nothing held, gives up.
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if event.keyCode == 53, flags.isDisjoint(with: [.control, .option, .command, .shift]) {
                self.stopRecording()
                return nil
            }
            var held: KeyModifiers = []
            if flags.contains(.control) { held.insert(.control) }
            if flags.contains(.option) { held.insert(.option) }
            if flags.contains(.shift) { held.insert(.shift) }
            if flags.contains(.command) { held.insert(.command) }
            // The key itself, not what Shift makes of it: Shift-comma is
            // recorded as the comma key.
            let key = self.keys[event.keyCode].map { String($0) } ?? event.charactersIgnoringModifiers
            if let recorded = ShortcutText.config(held: held, keyCode: event.keyCode, characters: key) {
                self.draft.shortcut = recorded
                self.stopRecording()
            } else {
                self.shortcutNote = "That cannot be a shortcut. Hold Control (⌃), Option (⌥) or Command (⌘) and "
                    + "press another key."
            }
            return nil
        }
    }

    func stopRecording() {
        if let shortcutMonitor {
            NSEvent.removeMonitor(shortcutMonitor)
        }
        shortcutMonitor = nil
        recordingShortcut = false
    }

    func revert() {
        stopRecording()
        draft = saved
        tools = savedTools
        patternsText = saved.patterns.joined(separator: "\n")
        showLists(of: saved)
        apiKey = ""
        voiceApiKey = ""
        note("")
    }

    /// Hands every change to the engine. Nothing is kept from a change the
    /// engine refuses; its reason is shown.
    func save() {
        guard let cli = cli() else {
            note("The engine was not found, so nothing was saved.", failed: true)
            return
        }
        stopRecording()
        draft.patterns = typedPatterns
        for (setting, list) in Self.lists {
            draft[keyPath: list] = typedList(setting)
        }
        // A list of apps is written only where it names other apps than
        // the saved one, so that the order in the file is left alone.
        for (right, list) in Self.appLists {
            let rows = AppRows.entries(appRows, right: right)
            draft[keyPath: list] = AppRows.same(rows, saved[keyPath: list]) ? saved[keyPath: list] : rows
        }
        let kept = AppRows.entries(privateRows, on: true)
        draft.privateApps = AppRows.same(kept, saved.privateApps) ? saved.privateApps : kept
        let switchedOff = AppRows.entries(privateRows, on: false)
        let (draft, saved, tools, savedTools, apiKey, envFile) =
            (self.draft, self.saved, self.tools, self.savedTools, self.apiKey, self.envFile)
        let voiceApiKey = self.voiceApiKey
        busy = true
        note("Saving…")
        DispatchQueue.global(qos: .userInitiated).async {
            var problem: String?
            if !apiKey.isEmpty {
                // The variable the chosen service reads its key from.
                let name = draft.preset(draft.modelPreset)?.apiKeyEnv ?? draft.apiKeyEnv
                if name.isEmpty {
                    problem = "this model needs no API key"
                } else {
                    // Into the Keychain, through the engine, and out of the
                    // file an earlier version of this app kept it in.
                    let stored = cli.run(["key", "set", name], input: apiKey + "\n")
                    if stored.succeeded {
                        try? EnvFile.remove(name, from: envFile)
                    } else {
                        problem = "the API key could not be saved: \(stored.problem)"
                    }
                }
            }
            if problem == nil, !voiceApiKey.isEmpty {
                let name = draft.voiceKeyEnv.trimmingCharacters(in: .whitespaces)
                if name.isEmpty {
                    problem = "this voice service needs no API key"
                } else {
                    let stored = cli.run(["key", "set", name], input: voiceApiKey + "\n")
                    if !stored.succeeded {
                        problem = "the voice model's API key could not be saved: \(stored.problem)"
                    }
                }
            }
            if problem == nil, let arguments = draft.arguments(changingFrom: saved) {
                let result = cli.run(arguments)
                if !result.succeeded {
                    problem = result.problem
                }
            }
            if problem == nil {
                for (tool, old) in zip(tools, savedTools) {
                    guard let arguments = tool.arguments(changingFrom: old) else { continue }
                    let result = cli.run(arguments)
                    if !result.succeeded {
                        problem = result.problem
                        break
                    }
                }
            }
            DispatchQueue.main.async {
                self.busy = false
                if let problem {
                    self.note("Not saved: \(problem)", failed: true)
                    return
                }
                self.offeringTools = false
                UserDefaults.standard.set(switchedOff, forKey: Self.privateOffKey)
                self.note("Saved. ClawDive is using the new settings.")
                self.onSaved?()
                self.load(keepingMessage: true)
            }
        }
    }

    /// Asks the engine to find out which coordinate system the model
    /// answers in, by having it click things on a picture, and to save it.
    /// It works on the saved settings, so changes are saved first.
    func calibrate() {
        guard !busy else { return }
        guard !changed else {
            note("Save your changes first: the check uses the model that is saved.", failed: true)
            return
        }
        guard let cli = cli() else {
            note("The engine was not found.", failed: true)
            return
        }
        busy = true
        note("Asking the model to click four things on a test picture, in each system. This takes about half a minute…")
        DispatchQueue.global(qos: .userInitiated).async {
            let result = cli.run(["calibrate", "--set"], timeout: 240)
            // Its last line says what it found, and whether it saved.
            let said = result.stdout.split(whereSeparator: \.isNewline).map(String.init)
            let summary = said.suffix(2).joined(separator: " ")
            DispatchQueue.main.async {
                self.busy = false
                if summary.isEmpty {
                    self.note("The check did not run: \(result.problem)", failed: true)
                    return
                }
                self.note(summary, failed: !result.succeeded)
                if result.succeeded {
                    self.onSaved?()
                    self.load(keepingMessage: true)
                }
            }
        }
    }

    /// Fills in what a newly chosen service brings with it.
    func modelPresetChanged() {
        if draft.modelPreset == saved.modelPreset {
            draft.modelName = saved.modelName
        } else if let preset = draft.preset(draft.modelPreset) {
            draft.modelName = preset.model
        }
    }

    /// A newly switched-on model for positions starts from the service the
    /// screen model uses, with a small model that sees pictures.
    func pointerToggled() {
        guard draft.pointerEnabled else { return }
        if draft.pointerPreset.isEmpty {
            draft.pointerPreset = draft.modelPreset.isEmpty ? "anthropic" : draft.modelPreset
        }
        if draft.pointerModel.isEmpty, draft.pointerPreset == "anthropic" {
            draft.pointerModel = "claude-haiku-5-5"
        }
    }

    func commanderToggled() {
        if draft.commanderEnabled, draft.commanderPreset.isEmpty {
            draft.commanderPreset = draft.modelPreset.isEmpty ? "anthropic" : draft.modelPreset
        }
    }

    /// The hint under the voice model's fields.
    var voiceModelHint: String {
        let said = "You speak, press Return, and the text is shown for you to check; a second Return runs it."
        guard let service = VoiceService.at(draft.voiceServer) else {
            return "Any server with OpenAI's audio/transcriptions endpoint works. " + said
        }
        if service.keyEnv.isEmpty {
            let model = draft.voiceModel.isEmpty ? service.model : draft.voiceModel
            return "The recording stays on this Mac and no key is needed. Ollama has to be running, and the "
                + "model fetched once with: ollama pull \(model). " + said
        }
        return "The recording is sent to \(service.title). Its key is kept in the Keychain as \(service.keyEnv); "
            + "leave the field empty to keep the one in use. " + said
    }

    /// The hint under the API key field.
    var keyHint: String {
        let name = draft.preset(draft.modelPreset)?.apiKeyEnv ?? draft.apiKeyEnv
        if name.isEmpty {
            return "This service runs on your Mac and needs no key."
        }
        return "Kept in the Keychain as \(name). Leave empty to keep the key in use, or if you signed in "
            + "another way."
    }

    // MARK: Approval on the phone

    func newTopic() {
        guard let cli = cli() else { return }
        busy = true
        DispatchQueue.global(qos: .userInitiated).async {
            let result = cli.run(["approval", "new-topic"])
            let topic = result.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            DispatchQueue.main.async {
                self.busy = false
                guard result.succeeded, !topic.isEmpty else {
                    self.note("No topic could be made: \(result.problem)", failed: true)
                    return
                }
                self.draft.ntfyTopic = topic
                self.note("A new topic is filled in. Subscribe to it in the ntfy app on your phone, then save.")
            }
        }
    }

    func copyTopic() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(draft.ntfyTopic, forType: .string)
        note("Copied. Paste it into the ntfy app, and treat it as a password.")
    }

    /// The address other agents reach ClawDive at, as they are given it.
    var agentsAddress: String {
        "http://\(draft.agentsListen)/mcp"
    }

    func copyAgentsAddress() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(agentsAddress, forType: .string)
        note("Copied the address.")
    }

    /// Puts the token other agents present on the clipboard. The engine
    /// reads it from where it is kept, and makes one if there is none.
    func copyAgentsToken() {
        guard let cli = cli() else { return }
        busy = true
        DispatchQueue.global(qos: .userInitiated).async {
            let result = cli.run(["mcp", "--token"], timeout: 15)
            let token = result.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            DispatchQueue.main.async {
                self.busy = false
                if result.succeeded, !token.isEmpty {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(token, forType: .string)
                    self.note("Copied. The agent sends it as its bearer token. Treat it as a password.")
                } else {
                    self.note("The token could not be read: \(result.problem)", failed: true)
                }
            }
        }
    }

    func testPhone() {
        guard !changed else {
            note("Save first; the test uses the saved settings.", failed: true)
            return
        }
        guard let cli = cli() else { return }
        busy = true
        note("A test prompt is on its way to your phone. Answer it there…")
        let wait = TimeInterval(saved.timeoutSecs) + 30
        DispatchQueue.global(qos: .userInitiated).async {
            let result = cli.run(["approval", "test"], timeout: wait)
            let answer = result.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            DispatchQueue.main.async {
                self.busy = false
                if result.succeeded {
                    self.note("It works: your phone answered \"\(answer)\".")
                } else {
                    self.note("The test did not work: \(result.problem)", failed: true)
                }
            }
        }
    }
}

/// The settings window's contents.
struct SettingsView: View {
    @ObservedObject var model: SettingsModel

    var body: some View {
        VStack(spacing: 0) {
            TabView(selection: $model.tab) {
                general.tabItem { Label("General", systemImage: "gearshape") }.tag(SettingsTab.general)
                models.tabItem { Label("Models", systemImage: "cpu") }.tag(SettingsTab.models)
                toolList.tabItem { Label("Tools", systemImage: "terminal") }.tag(SettingsTab.tools)
                approval.tabItem { Label("Approval", systemImage: "hand.raised") }.tag(SettingsTab.approval)
                lists.tabItem { Label("Sites & Apps", systemImage: "checklist") }.tag(SettingsTab.lists)
                privacy.tabItem { Label("Privacy", systemImage: "lock") }.tag(SettingsTab.privacy)
            }
            .padding(12)
            Divider()
            HStack(alignment: .center, spacing: 12) {
                if model.busy {
                    ProgressView().controlSize(.small)
                }
                Text(model.message)
                    .font(.callout)
                    .foregroundStyle(model.failed ? Color.red : Color.secondary)
                    .lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Revert") { model.revert() }
                    .disabled(!model.changed || model.busy)
                Button("Save") { model.save() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!model.changed || model.busy)
            }
            .padding(12)
        }
        .frame(width: 660, height: 560)
    }

    private func hint(_ text: String) -> some View {
        Text(text).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }

    private var general: some View {
        Form {
            Section {
                LabeledContent("Shortcut for a new task") {
                    Button(model.recordingShortcut ? "Press the keys…" : ShortcutText.display(model.draft.shortcut)) {
                        model.recordShortcut()
                    }
                }
                hint(model.shortcutNote.isEmpty
                    ? "Click it, then press the new shortcut. It needs Control (⌃), Option (⌥) or Command (⌘). "
                        + "Escape leaves it as it is."
                    : model.shortcutNote)
            }
            Section("Version and updates") {
                LabeledContent("This is ClawDive") {
                    Text(model.version.isEmpty ? "version unknown" : model.version)
                        .textSelection(.enabled)
                }
                Picker("Look for a newer version", selection: $model.draft.updates) {
                    Text("Only when I ask").tag("off")
                    Text("Once a day, and tell me").tag("check")
                    Text("Once a day, and install it").tag("install")
                }
                Button("Check for Updates Now") { model.onCheckForUpdates?() }
                if !model.updateNote.isEmpty {
                    hint(model.updateNote)
                }
                hint("Looking means one request to GitHub for ClawDive's latest release. Nothing is asked of "
                    + "anyone while this is set to \"Only when I ask\". An update is installed by itself only if "
                    + "it is signed by the same identity as this app, so that macOS keeps its permissions; "
                    + "otherwise you are told and can install it from the menu.")
            }
            Section("Saying a task instead of typing it") {
                TextField("Language", text: $model.draft.voiceLanguage, prompt: Text("the Mac's own, or de-CH, en-GB…"))
                if model.draft.voiceEngine == "apple" {
                    Toggle("Never send what I say to Apple", isOn: $model.draft.voiceOnDeviceOnly)
                    hint("macOS turns what you say into text, and the words appear as you speak; Return runs the "
                        + "task. With the switch on, a language that macOS cannot recognise on the Mac itself is "
                        + "refused rather than sent to Apple's servers. This needs Dictation or Siri switched on "
                        + "in System Settings. A voice model can do the job instead: see Models.")
                } else {
                    hint("A voice model turns what you say into text. Which one is set under Models.")
                }
                hint("The shortcut for a spoken task is voice_shortcut under [app] in the config file "
                    + "(Control-Option-V unless changed).")
            }
            Section("While a task has the screen") {
                Toggle("Show a glowing frame around the screen", isOn: $model.draft.screenFrame)
                hint("The frame comes up when a task first looks at the screen or acts on it, pulses while it "
                    + "works, and is steady and dim while it waits for you. A task that only runs commands "
                    + "shows none. It is never part of a screenshot.")
            }
            Section("How far one task may go") {
                TextField("Steps", value: $model.draft.maxSteps, format: .number)
                TextField("Cost in dollars", value: $model.draft.maxCost, format: .number.precision(.fractionLength(0...2)))
                hint("ClawDive keeps trying other ways until a task is done, so these two limits are what ends "
                    + "one that cannot be done. A cost of 0 sets no limit; the cost of each task is shown when "
                    + "it ends.")
            }
            Section {
                Picker("Ask before acting", selection: $model.draft.confirm) {
                    Text("Before actions that send, delete or run commands").tag("risky")
                    Text("Before every action").tag("always")
                    Text("Never (not recommended)").tag("never")
                }
                Picker("Entering text", selection: $model.draft.typing) {
                    Text("Paste it: fast and exact").tag("paste")
                    Text("Type it key by key").tag("keys")
                }
            }
            Section {
                LabeledContent("Config file", value: model.saved.file)
                hint("Everything here is kept in that file, which can also be edited by hand.")
            }
        }
        .formStyle(.grouped)
    }

    private var models: some View {
        Form {
            Section("The model that works the screen") {
                Picker("Service", selection: $model.draft.modelPreset) {
                    if model.draft.modelPreset.isEmpty {
                        Text("Custom, set in the config file").tag("")
                    }
                    ForEach(model.draft.presets) { preset in
                        Text(preset.title).tag(preset.name)
                    }
                }
                TextField("Model", text: $model.draft.modelName, prompt: Text("its name, as the service spells it"))
                SecureField("API key", text: $model.apiKey, prompt: Text("leave empty to keep the one in use"))
                hint(model.keyHint)
                Picker("Positions on the screen", selection: $model.draft.coordinates) {
                    Text("In pixels of the screenshot").tag("image_pixels")
                    Text("On a grid from 0 to 1000").tag("normalized_1000")
                }
                Button("Find out which this model uses") { model.calibrate() }
                    .disabled(model.busy)
                hint("A model names where to click in one of two ways, and most are right in only one: with the "
                    + "wrong one it looks as if it could not click. Claude uses pixels. For another model, let "
                    + "ClawDive find out: it has the model click four things on a test picture, which costs eight "
                    + "short calls, and saves what works.")
            }
            Section("The model that decides and runs commands") {
                Toggle("Use a separate, faster model for this", isOn: $model.draft.commanderEnabled)
                if model.draft.commanderEnabled {
                    Picker("Service", selection: $model.draft.commanderPreset) {
                        if model.draft.commanderPreset.isEmpty {
                            Text("Choose…").tag("")
                        }
                        ForEach(model.draft.presets) { preset in
                            Text(preset.title).tag(preset.name)
                        }
                    }
                    TextField(
                        "Model", text: $model.draft.commanderModel, prompt: Text("for example claude-haiku-5-5"))
                }
                hint("This job reads no screenshots, so a small model is enough and much quicker. Without it, the "
                    + "model above does both jobs.")
            }
            Section("The model that finds positions on the screen") {
                Toggle("Use a separate model for this", isOn: $model.draft.pointerEnabled)
                if model.draft.pointerEnabled {
                    Picker("Service", selection: $model.draft.pointerPreset) {
                        if model.draft.pointerPreset.isEmpty {
                            Text("Choose…").tag("")
                        }
                        ForEach(model.draft.presets) { preset in
                            Text(preset.title).tag(preset.name)
                        }
                    }
                    TextField(
                        "Model", text: $model.draft.pointerModel, prompt: Text("for example claude-haiku-5-5"))
                    Picker("Positions on the screen", selection: $model.draft.pointerCoordinates) {
                        Text("In pixels of the screenshot").tag("image_pixels")
                        Text("On a grid from 0 to 1000").tag("normalized_1000")
                    }
                }
                hint("The model that works the screen then names what it wants to click, and this one finds it "
                    + "on the same screenshot. It is for a screen model that reasons well and aims badly. It "
                    + "costs one more call for each thing clicked, and it needs to see pictures. Claude answers "
                    + "in pixels; Qwen's vision models on the grid. Not used while the screen model runs on "
                    + "this Mac and this one does not, since the screenshot would then leave the Mac.")
            }
            Section("The model that turns speech into text") {
                Toggle("Use a voice model for spoken tasks", isOn: Binding(
                    get: { model.draft.voiceEngine == "model" },
                    set: { model.draft.voiceEngine = $0 ? "model" : "apple" }
                ))
                if model.draft.voiceEngine == "model" {
                    Picker("Service", selection: Binding(
                        get: { model.draft.voiceService },
                        set: { model.draft.chooseVoiceService($0) }
                    )) {
                        if model.draft.voiceService.isEmpty {
                            Text(model.draft.voiceServer.isEmpty ? "Choose…" : "Another server").tag("")
                        }
                        ForEach(VoiceService.all) { service in
                            Text(service.title).tag(service.name)
                        }
                    }
                    TextField("Server", text: $model.draft.voiceServer, prompt: Text("its address, ending in /v1"))
                    TextField("Model", text: $model.draft.voiceModel, prompt: Text("its name, as the server spells it"))
                    if !model.draft.voiceKeyEnv.isEmpty {
                        SecureField("API key", text: $model.voiceApiKey, prompt: Text("leave empty to keep the one in use"))
                    }
                    hint(model.voiceModelHint)
                } else {
                    hint("Without one, macOS turns what you say into text, which needs Dictation or Siri switched "
                        + "on. A voice model needs neither, and can run on this Mac with Ollama.")
                }
            }
        }
        .formStyle(.grouped)
        .onChange(of: model.draft.modelPreset) { model.modelPresetChanged() }
        .onChange(of: model.draft.commanderEnabled) { model.commanderToggled() }
        .onChange(of: model.draft.pointerEnabled) { model.pointerToggled() }
    }

    private var toolList: some View {
        Form {
            Section {
                if model.offeringTools {
                    Text("ClawDive found command-line tools on this Mac. Which may it use?").font(.headline)
                }
                hint("Where one of these tools can do a task, ClawDive uses it in place of the screen: the task "
                    + "takes seconds, and no screenshot is sent anywhere. Before a tool changes anything, ClawDive "
                    + "shows you the exact command and waits for your yes. Nothing is used until you switch it on.")
            }
            Section("Built in") {
                Toggle(isOn: $model.draft.builtinWeb) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Read the web without the browser").font(.headline)
                        Text("Fetches a public page as text, and saves files into Downloads. It does not reach "
                            + "this Mac or your local network, and never overwrites a file.")
                    }
                }
                Toggle("Ask before a file is saved into Downloads", isOn: $model.draft.downloadAsks)
                    .disabled(!model.draft.builtinWeb)
                Toggle(isOn: $model.draft.builtinAppleScript) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Run AppleScript").font(.headline)
                        Text("The direct way to ask an app for something or have it do something. You are asked "
                            + "about a script unless it stays within apps you listed for everything and does "
                            + "nothing that sends, deletes or pays. macOS asks once per app whether ClawDive "
                            + "may control it.")
                    }
                }
            }
            if model.tools.isEmpty {
                Section {
                    Text("None of the tools ClawDive knows is installed on this Mac.")
                    hint("It knows gog, gh, remindctl, things, himalaya, memo and shortcuts. Any other program can "
                        + "be added by hand in the config file.")
                }
            }
            ForEach($model.tools) { $tool in
                Section {
                    Toggle(isOn: $tool.inUse) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(tool.name).font(.headline)
                            Text(tool.about)
                            Text(tool.path).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    if tool.canReadFreely {
                        Toggle("May read without asking: \(tool.readsInWords)", isOn: $tool.readsFreely)
                            .disabled(!tool.inUse)
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    private var approval: some View {
        Form {
            Section {
                Picker("Ask for approval", selection: $model.draft.ask) {
                    Text("On this Mac").tag("screen")
                    Text("On my phone").tag("remote")
                    Text("On both; the first answer counts").tag("both")
                }
                TextField("Give up after (seconds)", value: $model.draft.timeoutSecs, format: .number)
                hint("A prompt can be answered for this long, wherever it was put, and once. After that the "
                    + "action is not carried out, and a late answer counts for nothing. An hour at most.")
            }
            Section("Your phone, through the ntfy app") {
                TextField("Topic", text: $model.draft.ntfyTopic, prompt: Text("clawdive-…"))
                TextField("Server", text: $model.draft.ntfyServer)
                TextField("Name of the phone", text: $model.draft.ntfyDevice, prompt: Text("for example Sam's iPhone"))
                HStack {
                    Button("Make a new topic") { model.newTopic() }
                    Button("Copy the topic") { model.copyTopic() }
                        .disabled(model.draft.ntfyTopic.isEmpty)
                    Button("Send a test to my phone") { model.testPhone() }
                }
                .disabled(model.busy)
                hint("The topic works as a password: whoever knows it can read the prompts and answer them. "
                    + "Subscribe to it in the ntfy app on your phone. The prompts pass through the ntfy server. "
                    + "The name is written into the approval log with every answer from the phone; ntfy "
                    + "itself does not say which device answered.")
            }
            Section("Other agents, such as OpenClaw or Claude Code") {
                Toggle("Let other agents hand ClawDive tasks while this app runs", isOn: $model.draft.agentsInApp)
                TextField("Listens on", text: $model.draft.agentsListen, prompt: Text("127.0.0.1:7777"))
                hint("An address on this Mac and a port. The same address is used by `clawdive mcp --http` "
                    + "and `clawdive service`. One that other machines can reach is refused unless allow_lan "
                    + "is set under [mcp] in the config file: nothing on this connection is encrypted.")
                if model.draft.agentsInApp {
                    LabeledContent("Address") {
                        Text(model.agentsAddress).textSelection(.enabled)
                    }
                    HStack {
                        Button("Copy the address") { model.copyAgentsAddress() }
                        Button("Copy the token") { model.copyAgentsToken() }
                    }
                    .disabled(model.busy)
                }
                hint("ClawDive then answers the Model Context Protocol at that address, for programs on this Mac. "
                    + "The token works as a password: whoever has it can start tasks here. Such a task runs "
                    + "like one of yours: it is shown on the screen, held to your lists of sites and apps, asked "
                    + "about where yours are, and stopped the same way. Leave this off if you run "
                    + "`clawdive service`: the two would want the same address.")
                Toggle("Let the agent that started a task answer its approval prompts",
                       isOn: $model.draft.agentMayApprove)
                hint("Off, prompts are answered by you alone, here or on your phone. On, the agent may answer "
                    + "them as well, so that you can approve in the chat you have with it. ClawDive cannot tell "
                    + "whether the agent asked you or decided by itself: the gate is then only as strong as "
                    + "that agent's own rules. Each of its answers is logged as the agent's.")
            }
        }
        .formStyle(.grouped)
    }

    /// The three answers to "what about one that is on no list".
    private func unlistedPicker(_ title: String, selection: Binding<String>) -> some View {
        Picker(title, selection: selection) {
            Text("Ask me, once per task").tag("ask")
            Text("Use it").tag("allow")
            Text("Do not use it").tag("block")
        }
    }

    /// A row for an app: its picture, its name with how it is known
    /// underneath, the row's own control, and a button that takes the row
    /// off the list.
    private func appRow<Control: View>(
        _ app: AppEntry, @ViewBuilder control: () -> Control, remove: @escaping () -> Void
    ) -> some View {
        HStack(spacing: 10) {
            Image(nsImage: model.icon(of: app))
                .resizable()
                .frame(width: 24, height: 24)
            VStack(alignment: .leading, spacing: 1) {
                Text(app.name)
                Text(app.caption).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            Spacer(minLength: 8)
            control()
            Button(action: remove) {
                Image(systemName: "minus.circle")
            }
            .buttonStyle(.borderless)
            .help("Take \(app.name) off this list")
        }
    }

    /// A list edited as text, one entry per line.
    private func listEditor(_ setting: String) -> some View {
        TextEditor(text: model.listBinding(setting)).font(.system(.body, design: .monospaced))
    }

    /// The forms a line of the lists of sites can take, each with what it
    /// covers.
    private static let siteExamples: [(entry: String, covers: String)] = [
        ("wikipedia.org", "the site and all of its subdomains, such as en.wikipedia.org"),
        ("en.wikipedia.org", "that subdomain and what is under it, not de.wikipedia.org"),
        ("github.com/rust-lang", "only addresses on github.com that begin with /rust-lang"),
        ("https://docs.rs/serde", "a whole address works too: its site and path are what count"),
        ("*", "every site. Under \"Never used\" it leaves only the first list"),
    ]

    private var siteExamples: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("What a line can be").font(.caption).foregroundStyle(.secondary)
            ForEach(0..<Self.siteExamples.count, id: \.self) { index in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Text(Self.siteExamples[index].entry)
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(width: 160, alignment: .leading)
                    Text(Self.siteExamples[index].covers)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Text("A * stands for every site only when it is alone on its line. *.example.com is read as "
                + "example.com, which covers its subdomains already; a * anywhere else is not accepted.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var lists: some View {
        Form {
            Section("Web sites") {
                unlistedPicker("A site that is on neither list", selection: $model.draft.sitesUnlisted)
                LabeledContent("Used without asking") {
                    listEditor("sites.allow").frame(height: 70)
                }
                LabeledContent("Never used") {
                    listEditor("sites.block").frame(height: 54)
                }
                siteExamples
                hint("One site per line. Where both lists match, the more specific entry decides: with "
                    + "github.com under \"Never used\" and github.com/rust-lang under \"Used without asking\", "
                    + "only that part of GitHub is used. The lists cover the fetch and download tools, addresses "
                    + "ClawDive types, and the page a browser shows: on a blocked page ClawDive does nothing, and "
                    + "the page is blanked in the screenshot. A prompt about a site has a button that puts it on "
                    + "the first list.")
            }
            Section("Apps") {
                unlistedPicker("An app that is not in this list", selection: $model.draft.appsUnlisted)
                ForEach(model.appRows) { row in
                    appRow(row.app) {
                        Picker("What ClawDive may do in \(row.app.name)", selection: model.right(of: row.id)) {
                            Text("Everything").tag("full")
                            Text("Look only").tag("read")
                            Text("Never").tag("never")
                        }
                        .labelsHidden()
                        .pickerStyle(.segmented)
                        .fixedSize()
                    } remove: {
                        model.removeApp(row.id)
                    }
                }
                Button {
                    model.addApps()
                } label: {
                    Label("Add an App…", systemImage: "plus")
                }
                hint("Looking is clicking, scrolling, finding and copying; typing, pasting, menus and other "
                    + "changes are then asked about. A click can still change something, on a checkbox for "
                    + "instance. An app added here is known by its identifier, shown under its name, so it is "
                    + "recognised in every language and after it is renamed. A line that says \"by name\" came "
                    + "from the config file or from a prompt, and matches any app with that name. Apps kept out "
                    + "of screenshots are under Privacy.")
            }
            if model.draft.confirm == "never" {
                Section {
                    hint("\"Ask before acting\" is set to never, so nobody is asked: where a list says to ask, "
                        + "the site or app is used. The lists of what is never used still hold.")
                }
            }
        }
        .formStyle(.grouped)
    }

    private var privacy: some View {
        Form {
            Section {
                Toggle("Blank secrets in what command-line tools print", isOn: $model.draft.redact)
                hint("Before a tool's output is sent to the model, keys and tokens, private keys, passwords written "
                    + "as a name and a value, one-time codes and card numbers are replaced with a note. This goes "
                    + "by shape: a secret written in a sentence is not caught.")
            }
            Section("Apps kept out of screenshots") {
                ForEach(model.privateRows) { row in
                    appRow(row.app) {
                        Toggle("Keep \(row.app.name) out of screenshots", isOn: model.isPrivate(row.id))
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                    } remove: {
                        model.removePrivateApp(row.id)
                    }
                }
                Button {
                    model.addPrivateApps()
                } label: {
                    Label("Add an App…", systemImage: "plus")
                }
                hint("The windows of the apps that are switched on are left out of every screenshot, and "
                    + "ClawDive does not click into them, type into them or open them. Add a messenger or "
                    + "anything else you keep private. An app that is switched off stays in this list and is "
                    + "treated like any other app. Notification banners are not covered.")
            }
            Section {
                Toggle("Black out secrets that show on the screen", isOn: $model.draft.redactScreen)
                hint("The text in each screenshot is read on this Mac, and lines that hold a key, token, password "
                    + "or card number are blacked out before the screenshot is sent. It goes by shape and reading "
                    + "text from an image misreads now and then, so it cannot catch everything.")
            }
            Section("Sign-in details ClawDive may fill in") {
                ForEach(model.credentials, id: \.name) { credential in
                    HStack {
                        Text(credential.name).fontWeight(.medium)
                        Text("for \(credential.place)" + (credential.username.isEmpty ? "" : ", as \(credential.username)"))
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Remove") { model.removeCredential(credential.name) }.disabled(model.busy)
                    }
                }
                TextField("Name", text: $model.newCredentialName, prompt: Text("github"))
                Picker("It is for", selection: $model.newCredentialIsApp) {
                    Text("A web site").tag(false)
                    Text("An app").tag(true)
                }
                TextField(
                    model.newCredentialIsApp ? "App" : "Site", text: $model.newCredentialPlace,
                    prompt: Text(model.newCredentialIsApp ? "Tunnelblick" : "github.com"))
                TextField("User name", text: $model.newCredentialUser)
                SecureField("Password", text: $model.newCredentialPassword)
                HStack {
                    Button("Store") { model.addCredential() }.disabled(!model.canAddCredential)
                    Text(model.credentialNote)
                        .font(.caption)
                        .foregroundStyle(model.credentialFailed ? Color.red : Color.secondary)
                }
                hint("The password goes into your Keychain and is not shown again, here or anywhere. When a task "
                    + "needs it, ClawDive types it itself, key by key, into a password field, and only on that "
                    + "site or in that app. The model is told the name and what it is for, never the password, "
                    + "and the password is blacked out wherever it is read on the screen afterwards. You are "
                    + "asked each time, unless a saved task was given the credential.")
            }
            Section("Also blank whatever matches these patterns, one per line") {
                TextEditor(text: $model.patternsText)
                    .font(.system(.body, design: .monospaced))
                    .frame(height: 90)
                hint("Regular expressions. An account number, for example: CH\\d{2}(?: ?\\d{4}){4} ?\\d")
            }
        }
        .formStyle(.grouped)
    }
}

/// Owns the settings window.
final class SettingsWindowController {
    private var window: NSWindow?

    /// Whether the window is on the screen, where it may hold changes that
    /// have not been saved.
    var isVisible: Bool { window?.isVisible == true }

    /// Shows the window on `tab`, with freshly read settings.
    func show(_ model: SettingsModel, tab: SettingsTab? = nil) {
        if let tab {
            model.tab = tab
        }
        if window == nil {
            let window = NSWindow(contentViewController: NSHostingController(rootView: SettingsView(model: model)))
            window.title = "ClawDive Settings"
            window.styleMask = [.titled, .closable, .miniaturizable]
            window.isReleasedWhenClosed = false
            window.center()
            self.window = window
        }
        if window?.isVisible != true {
            model.load()
        }
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
    }
}
