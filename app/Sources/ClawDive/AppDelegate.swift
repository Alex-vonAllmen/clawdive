import AppKit
import Carbon.HIToolbox
import ClawDiveKit

/// The menu-bar app: owns the windows and relays between the user, the Mac
/// and the Rust engine.
///
/// The engine decides what happens. This class acts on the desktop only when
/// the engine sends a `perform` request, which it does only for an action
/// that has passed its approval gate.
final class AppDelegate: NSObject, NSApplicationDelegate {
    private var statusItem: NSStatusItem!
    private let stateItem = NSMenuItem(title: "Starting…", action: nil, keyEquivalent: "")
    private let newTaskItem = NSMenuItem(title: "New Task…", action: #selector(showComposer), keyEquivalent: "")
    private let spokenTaskItem = NSMenuItem(
        title: "New Spoken Task…", action: #selector(showVoiceComposer), keyEquivalent: "")
    private let stopItem = NSMenuItem(title: "Stop Task", action: #selector(stopTask), keyEquivalent: "")
    private let recordItem = NSMenuItem(title: "Record a Task…", action: #selector(toggleRecording), keyEquivalent: "")
    private let savedTasksItem = NSMenuItem(title: "Saved Tasks", action: nil, keyEquivalent: "")
    private let pauseScheduleItem = NSMenuItem(
        title: "Pause Scheduled Starts", action: #selector(togglePauseSchedule), keyEquivalent: "")
    /// Shown once a newer build of the app is on disk.
    private let updateItem = NSMenuItem(
        title: "Restart to Update", action: #selector(restartToUpdate), keyEquivalent: "")
    /// Looks for a newer release when the user asks. Its title names the
    /// release once one is known.
    /// Says, while the app serves other agents, where it does. Hidden
    /// otherwise.
    private let agentsItem = NSMenuItem(title: "", action: nil, keyEquivalent: "")
    private let checkUpdatesItem = NSMenuItem(
        title: "Check for Updates…", action: #selector(checkForUpdatesFromMenu), keyEquivalent: "")
    /// Whether the app looks for a newer release by itself: "off", "check"
    /// or "install", as the engine reports it from the config file.
    private var updatesMode = "off"
    /// Set while a look for a release, or its installation, is under way.
    private var updating = false
    private var updateCheckTimer: Timer?
    private static let lastUpdateCheckKey = "lastUpdateCheck"
    private static let toldUpdateKey = "updateToldAbout"
    private let composer = Composer()
    private let overlay = StatusOverlay()
    private var hotKey: HotKey?
    private var voiceHotKey: HotKey?
    /// How a spoken task becomes text, as the engine reports it.
    private var voice = VoiceSettings()
    /// The microphone session of the task being spoken, if one is.
    private var dictation: Dictation?
    /// The shortcut that opens the task window. The engine reports the
    /// user's choice from the config file once it has started.
    private var shortcut = Shortcut.standard
    /// The keys of the keyboard layout in use.
    private var layout: [Character: KeyStroke] = [:]
    private var escapeMonitor: Any?
    private var lastEscape = Date.distantPast
    /// Watches for the user's own mouse and keyboard input while a task
    /// runs, so that the engine can keep the agent's hands off meanwhile.
    private var userInputMonitor: Any?
    private var lastUserInputReport = Date.distantPast
    /// When the agent last acted, and when a dialog of this app last
    /// closed: input right after either is not the user taking over.
    private var lastPerform = Date.distantPast
    private var lastModal = Date.distantPast
    private var modalOpen = false

    private var engine: EngineProcess?
    private var input: InputDriver?
    /// Input events wait between one another, so they run off the main thread.
    private let inputQueue = DispatchQueue(label: "clawdive.input")
    private var taskRunning = false
    private var engineReady = false
    /// The id of the engine's `confirm` request whose dialog is on screen.
    private var openConfirmID: Int?
    /// Set while the engine is being restarted on purpose, after a change
    /// of settings, so that its exit is not reported as a problem.
    private var restarting = false
    /// A restart that has to wait for the running task to end.
    private var restartWhenIdle = false
    /// The model the engine reported when it started, for the task record.
    private var modelName = "model unknown"
    /// What happened in each task, kept on disk for looking at afterwards.
    private let taskLog = TaskLog(folder: TaskLog.standardFolder)
    /// Notices a newer build of this app on disk, and whether one is there.
    private var buildWatch: BuildWatch?
    private var updateReady = false
    private var updateTimer: Timer?

    private let settingsWindow = SettingsWindowController()
    /// The recording of a task that is being made, if one is.
    private var recorder: TaskRecorder?
    /// Set from the moment a recording stops until its steps are shown.
    private var derivingSteps = false
    private let reviewModel = TaskReviewModel()
    private let reviewWindow = TaskReviewWindowController()
    /// The saved tasks as last listed by the engine, and their folder.
    private var savedTasks: [SavedTaskDraft] = []
    private var savedTasksFolder = ""
    /// Scheduled starts that were taken from the engine and wait for the
    /// Mac to be free, earliest first.
    private var scheduledStarts: [ScheduledStart] = []
    /// The start that is being counted down to, and the seconds left.
    private var countingDown: (start: ScheduledStart, left: Int)?
    private var countdownTimer: Timer?
    /// Whether another try at starting the waiting tasks is already set.
    private var scheduleRetrySet = false
    /// Looks at the schedules again: when the next start is due, and
    /// every few minutes in any case.
    private var scheduleTimer: Timer?
    /// The next start by itself, for the menu.
    private var nextScheduled: (name: String, at: Date)?
    private static let pausedKey = "scheduledStartsPaused"
    /// Whether the user has switched scheduled starts off for now.
    private var schedulePaused: Bool {
        get { UserDefaults.standard.bool(forKey: Self.pausedKey) }
        set { UserDefaults.standard.set(newValue, forKey: Self.pausedKey) }
    }
    private lazy var settings: SettingsModel = {
        let model = SettingsModel(
            cli: { [weak self] in self?.engineCLI() }, envFile: envFileURL, layout: KeyMap.currentLayout())
        model.onSaved = { [weak self] in self?.restartEngine() }
        model.onCheckForUpdates = { [weak self] in self?.checkForUpdates(byUser: true) }
        return model
    }()
    private lazy var auditWindow = AuditWindowController(cli: { [weak self] in self?.engineCLI() })
    /// The frame around the screen while a task has it.
    private let takeoverFrame = TakeoverFrame()
    private var envFileURL: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".config/clawdive/env")
    }

    /// What the menu-bar icon says about the app.
    private enum Mood {
        case idle, working, problem
    }

    // MARK: Launch

    func applicationDidFinishLaunching(_ notification: Notification) {
        buildMainMenu()
        buildMenu()
        // The first read of text on a screen takes most of a minute in a
        // newly installed app. It is made now, so that a task need not wait.
        DispatchQueue.global(qos: .utility).async { TextReader.warmUp() }
        layout = KeyMap.currentLayout()
        input = InputDriver(layout: layout)
        composer.onSubmit = { [weak self] task in self?.start(task) }
        composer.onStopListening = { [weak self] in self?.finishListening(run: true) }
        composer.onEdit = { [weak self] in self?.typedWhileListening() }
        composer.onCancel = { [weak self] in
            self?.dictation?.cancel()
            self?.dictation = nil
        }

        // The standard shortcut opens the task window from anywhere until
        // the engine reports the one in the config file.
        register(Shortcut.standard)

        // Escape twice in quick succession stops a running task.
        escapeMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            self?.noteKeyDown(event)
        }

        let ownInput: NSEvent.EventTypeMask = [
            .mouseMoved, .leftMouseDown, .rightMouseDown, .otherMouseDown, .leftMouseDragged, .scrollWheel, .keyDown,
        ]
        userInputMonitor = NSEvent.addGlobalMonitorForEvents(matching: ownInput) { [weak self] event in
            self?.noteUserInput(event)
        }

        checkPermissions()
        startEngine()
        watchForNewBuild()
        reviewModel.onSave = { [weak self] task, replace, schedule in
            self?.saveReviewed(task, replace: replace, schedule: schedule)
        }
        reviewModel.onDiscard = { [weak self] in self?.reviewWindow.close() }
        refreshSavedTasks()
        // A Mac that wakes or is unlocked may have starts waiting.
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(lookAtSchedule), name: NSWorkspace.didWakeNotification, object: nil)
        DistributedNotificationCenter.default().addObserver(
            self, selector: #selector(lookAtSchedule), name: Notification.Name("com.apple.screenIsUnlocked"),
            object: nil)
        lookAtSchedule()
    }

    // MARK: Saved tasks that start by themselves

    /// Asks the engine which scheduled tasks are due and takes those
    /// starts. A start is handed out once, so what comes back here is this
    /// app's to run or to let go.
    @objc private func lookAtSchedule() {
        scheduleTimer?.invalidate()
        // In any case again in a few minutes: schedules change, and a
        // timer set before a sleep does not fire on time after it.
        scheduleTimer = Timer.scheduledTimer(withTimeInterval: 300, repeats: false) { [weak self] _ in
            self?.lookAtSchedule()
        }
        guard !schedulePaused, let cli = engineCLI() else { return }
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let asked = cli.run(["task", "due", "--json", "--claim"])
            guard asked.succeeded, let outlook = ScheduleOutlook(output: asked.stdout) else { return }
            DispatchQueue.main.async {
                guard let self else { return }
                for missed in outlook.missed {
                    self.overlay.show(
                        "A scheduled task did not start",
                        detail: "\"\(missed.name)\" was planned for \(ScheduleOutlook.clock(missed.planned)), "
                            + "and it is too late for that now.",
                        kind: .notice, for: 10)
                }
                self.scheduledStarts.append(contentsOf: outlook.due)
                self.nextScheduled = outlook.next
                self.showSavedTasks()
                // Look again right after the next start is due.
                if let next = outlook.next {
                    let wait = min(max(next.at.timeIntervalSinceNow + 2, 5), 300)
                    self.scheduleTimer?.invalidate()
                    self.scheduleTimer = Timer.scheduledTimer(withTimeInterval: wait, repeats: false) { [weak self] _ in
                        self?.lookAtSchedule()
                    }
                }
                self.startNextScheduled()
            }
        }
    }

    /// Starts the earliest waiting scheduled task if the Mac is free, with
    /// a countdown first. While it is not free, this is tried again; a
    /// start that waits past its lateness is let go.
    private func startNextScheduled() {
        guard countingDown == nil else { return }
        while let first = scheduledStarts.first, Date() > first.startBy {
            scheduledStarts.removeFirst()
            overlay.show(
                "A scheduled task did not start",
                detail: "\"\(first.name)\" was planned for \(ScheduleOutlook.clock(first.planned)), and the Mac "
                    + "was not free in time.",
                kind: .notice, for: 10)
        }
        guard let first = scheduledStarts.first else { return }
        let free = !taskRunning && recorder == nil && !derivingSteps && !modalOpen && dictation == nil
            && !composer.isVisible && !reviewWindow.isVisible && engineReady && !ScreenLock.isLocked
        guard free, !schedulePaused else {
            guard !scheduleRetrySet else { return }
            scheduleRetrySet = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 15) { [weak self] in
                self?.scheduleRetrySet = false
                self?.startNextScheduled()
            }
            return
        }
        scheduledStarts.removeFirst()
        countingDown = (first, 20)
        showCountdown()
        countdownTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            self?.countDown()
        }
    }

    private func showCountdown() {
        guard let countingDown else { return }
        var detail = "Starts in \(countingDown.left) seconds. Press Esc twice to skip it this time."
        if countingDown.start.unasked {
            detail += " It runs without questions."
        }
        overlay.show("Scheduled: \(countingDown.start.name)", detail: detail, kind: .notice)
    }

    private func countDown() {
        guard var current = countingDown else { return }
        current.left -= 1
        countingDown = current
        if current.left > 0 {
            showCountdown()
            return
        }
        countdownTimer?.invalidate()
        countdownTimer = nil
        countingDown = nil
        // Something may have come up in the last seconds.
        if taskRunning || recorder != nil || ScreenLock.isLocked {
            scheduledStarts.insert(current.start, at: 0)
            startNextScheduled()
            return
        }
        start(current.start.name, unwatched: true)
    }

    /// Lets the start that is being counted down to go, for this time.
    private func skipScheduledStart() {
        guard let current = countingDown else { return }
        countdownTimer?.invalidate()
        countdownTimer = nil
        countingDown = nil
        overlay.show("Skipped", detail: "\"\(current.start.name)\" does not start this time.", kind: .notice, for: 5)
        startNextScheduled()
    }

    @objc private func togglePauseSchedule() {
        schedulePaused.toggle()
        pauseScheduleItem.state = schedulePaused ? .on : .off
        if schedulePaused {
            // What was taken and has not started is let go.
            if countingDown != nil { skipScheduledStart() }
            scheduledStarts.removeAll()
            overlay.show(
                "Scheduled starts are paused", detail: "No saved task starts by itself until you switch this off.",
                kind: .notice, for: 6)
        } else {
            lookAtSchedule()
        }
    }

    // MARK: Recording a task and saved tasks

    /// Fills the Saved Tasks menu from what the engine last listed.
    private func showSavedTasks() {
        guard let menu = savedTasksItem.submenu else { return }
        menu.removeAllItems()
        if savedTasks.isEmpty {
            let none = NSMenuItem(title: "None yet. Record one, or see `clawdive task`.", action: nil, keyEquivalent: "")
            none.isEnabled = false
            menu.addItem(none)
        }
        if let next = nextScheduled, !schedulePaused {
            let line = NSMenuItem(
                title: "Next by itself: \(next.name) at \(ScheduleOutlook.clock(next.at))", action: nil,
                keyEquivalent: "")
            line.isEnabled = false
            menu.addItem(line)
            menu.addItem(.separator())
        }
        for task in savedTasks {
            let title = task.scheduleText.isEmpty ? task.name : "\(task.name)  ·  \(task.scheduleText)"
            let item = NSMenuItem(title: title, action: #selector(runSavedTask(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = task.name
            var tip = task.about
            if task.approval == "none" {
                tip += tip.isEmpty ? "" : " "
                tip += "Runs without questions."
            }
            item.toolTip = tip
            menu.addItem(item)
        }
        if !savedTasksFolder.isEmpty {
            menu.addItem(.separator())
            let folder = NSMenuItem(title: "Show Their Files", action: #selector(showSavedTasksFolder), keyEquivalent: "")
            folder.target = self
            menu.addItem(folder)
        }
    }

    /// Asks the engine for the saved tasks, off the main thread.
    private func refreshSavedTasks() {
        guard let cli = engineCLI() else { return }
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let listed = cli.run(["task", "list", "--json"])
            guard listed.succeeded, let list = SavedTaskList(output: listed.stdout) else { return }
            DispatchQueue.main.async {
                guard let self else { return }
                self.savedTasks = list.tasks
                self.savedTasksFolder = list.folder
                self.showSavedTasks()
            }
        }
    }

    @objc private func runSavedTask(_ sender: NSMenuItem) {
        guard let name = sender.representedObject as? String else { return }
        // A saved task is started by its name, here as anywhere.
        start(name)
    }

    @objc private func showSavedTasksFolder() {
        guard !savedTasksFolder.isEmpty else { return }
        NSWorkspace.shared.open(URL(fileURLWithPath: savedTasksFolder, isDirectory: true))
    }

    @objc private func toggleRecording() {
        if recorder != nil {
            endRecording()
            return
        }
        guard !taskRunning, !derivingSteps else {
            overlay.show("Not now", detail: "A task is running, or the last recording is still being worked on.", for: 5)
            return
        }
        guard let cli = engineCLI() else {
            overlay.show("The engine was not found", for: 5)
            return
        }
        let alert = NSAlert()
        alert.messageText = "Record a task?"
        alert.informativeText = """
            Do the task once, as you normally would, and choose Stop Recording from the menu when you are done. \
            ClawDive then works out the steps for you to check.

            While it records, ClawDive takes a picture of your main screen every second and notes where you click, \
            which shortcuts you press and how many characters you type. It does not note which characters. \
            The windows of the apps you keep private are left out of the pictures.

            When you stop, the pictures in which you did something are sent to \(modelName) to work out the steps. \
            Whatever else was on the screen in them is sent too, so keep passwords and private things out of view. \
            The recording is deleted from this Mac afterwards. It stops by itself after ten minutes.
            """
        alert.addButton(withTitle: "Record")
        alert.addButton(withTitle: "Cancel")
        guard runModal(alert) == .alertFirstButtonReturn else { return }

        // The apps to leave out are in the configuration, which the engine reads.
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let described = cli.run(["config", "--json"])
            let json = (try? JSONSerialization.jsonObject(with: Data(described.stdout.utf8))) as? JSONObject
            let privateApps = json.flatMap(SettingsSnapshot.init(json:))?.privateApps
            DispatchQueue.main.async {
                guard let self else { return }
                guard let privateApps else {
                    // Without the list, private windows could end up in the pictures.
                    self.overlay.show(
                        "Not recording", detail: "The settings could not be read: \(described.problem)", kind: .problem,
                        for: 8)
                    return
                }
                self.beginRecording(privateApps: privateApps)
            }
        }
    }

    private func beginRecording(privateApps: [String]) {
        guard recorder == nil, !taskRunning else { return }
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("clawdive-recording-\(UUID().uuidString)", isDirectory: true)
        let recorder = TaskRecorder(folder: folder, privateApps: privateApps)
        do {
            try recorder.start(onLimit: { [weak self] in self?.endRecording() })
        } catch {
            overlay.show("Recording could not start", detail: error.localizedDescription, kind: .problem, for: 8)
            return
        }
        self.recorder = recorder
        recordItem.title = "Stop Recording"
        newTaskItem.isEnabled = false
        spokenTaskItem.isEnabled = false
        setState("Recording a task…")
        overlay.show(
            "Recording", detail: "Do the task once. When you are done: Stop Recording, in the menu.", kind: .notice,
            for: 6)
    }

    /// Stops the recording and has the engine work out its steps.
    private func endRecording() {
        guard let recorder else { return }
        self.recorder = nil
        recorder.stop()
        recordItem.title = "Record a Task…"
        newTaskItem.isEnabled = true
        spokenTaskItem.isEnabled = true
        setState("Ready · \(modelName)")
        deriveSteps(from: recorder.folder)
    }

    private func deriveSteps(from folder: URL) {
        guard let cli = engineCLI() else {
            try? FileManager.default.removeItem(at: folder)
            return
        }
        derivingSteps = true
        overlay.show("Working out the steps…", detail: "From what you just did.", kind: .working)
        let model = modelName
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let output = cli.run(["task", "derive", folder.path, "--json"], timeout: 240)
            let derived = output.succeeded ? DerivedTask(output: output.stdout) : nil
            DispatchQueue.main.async {
                guard let self else { return }
                self.derivingSteps = false
                self.overlay.hide()
                if let derived {
                    try? FileManager.default.removeItem(at: folder)
                    self.reviewModel.show(derived, model: model)
                    self.reviewWindow.show(self.reviewModel)
                    return
                }
                // It did not work. The recording is kept only if the user
                // wants another try.
                let alert = NSAlert()
                alert.alertStyle = .warning
                alert.messageText = "The steps could not be worked out"
                alert.informativeText = output.succeeded ? "The engine's answer was not a task." : output.problem
                alert.addButton(withTitle: "Try Again")
                alert.addButton(withTitle: "Discard the Recording")
                if self.runModal(alert) == .alertFirstButtonReturn {
                    self.deriveSteps(from: folder)
                } else {
                    try? FileManager.default.removeItem(at: folder)
                }
            }
        }
    }

    /// Hands the reviewed task to the engine to keep, and then its
    /// schedule, if the user gave it one.
    private func saveReviewed(_ task: SavedTaskDraft, replace: Bool, schedule: ScheduleDraft) {
        guard let cli = engineCLI(), let encoded = task.encoded else {
            reviewModel.note("The engine was not found, so nothing was saved.", failed: true)
            return
        }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let saved = cli.run(replace ? ["task", "save", "--replace"] : ["task", "save"], input: encoded)
            // The schedule is the engine's to read: times and days as typed.
            var scheduled: EngineCLI.Output?
            if saved.succeeded, let arguments = schedule.arguments(name: task.name) {
                scheduled = cli.run(arguments)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                guard saved.succeeded else {
                    self.reviewModel.note(saved.problem, failed: true)
                    return
                }
                self.refreshSavedTasks()
                if let scheduled, !scheduled.succeeded {
                    // The task is kept; its schedule was not understood.
                    self.reviewModel.replace = true
                    self.reviewModel.note(
                        "Saved, but without its schedule: \(scheduled.problem)", failed: true)
                    return
                }
                self.reviewWindow.close()
                self.lookAtSchedule()
                self.overlay.show(
                    "Saved", detail: "\"\(task.name)\" is under Saved Tasks in the menu.", kind: .done, for: 6)
            }
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        engine?.terminate()
    }

    /// Opens the window on the chained record of every task, with the
    /// check that it and the approval log are as they were written.
    @objc private func showAudit() {
        auditWindow.show()
    }

    /// Opens the record of the most recent task: its steps, what came of
    /// each, and how it ended.
    @objc private func showLastTask() {
        guard let file = taskLog.latest else {
            overlay.show("No task has run yet", for: 4)
            return
        }
        NSWorkspace.shared.open(file)
    }

    // MARK: Updates

    /// Starts looking, every two seconds, for a newer build of this app in
    /// the place this one was started from.
    private func watchForNewBuild() {
        if CommandLine.arguments.contains(Relaunch.marker) {
            overlay.show("ClawDive was updated and has restarted", kind: .done, for: 6)
        }
        // Only an app bundle can be opened again by its path.
        guard Bundle.main.bundleURL.pathExtension == "app", let app = Bundle.main.executablePath else { return }
        var paths = [app]
        let engine = Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/clawdive-engine").path
        if FileManager.default.fileExists(atPath: engine) {
            paths.append(engine)
        }
        buildWatch = BuildWatch(paths: paths)
        let timer = Timer(timeInterval: 2, repeats: true) { [weak self] _ in self?.lookForNewBuild() }
        RunLoop.main.add(timer, forMode: .common)
        updateTimer = timer
    }

    /// Whether a restart would take something from the user: a task that
    /// is running, a window they are in, a question they are answering.
    private var busy: Bool { waitingFor != nil }

    /// What a restart is waiting for, in words for the menu, or `nil` if
    /// nothing stands in its way.
    private var waitingFor: String? {
        if taskRunning { return "a task is running" }
        if modalOpen { return "a question is open" }
        if dictation != nil { return "it is listening" }
        if recorder != nil || derivingSteps { return "a task is being recorded" }
        if countingDown != nil { return "a scheduled task is about to start" }
        if reviewWindow.isVisible { return "a recorded task is open for review" }
        if composer.isVisible { return "the task window is open" }
        if settingsWindow.isVisible { return "the Settings window is open" }
        return nil
    }

    private func lookForNewBuild() {
        if !updateReady {
            guard buildWatch?.check() == true else { return }
            updateReady = true
            updateItem.isHidden = false
            if busy {
                overlay.show(
                    "A newer ClawDive is ready",
                    detail: "It restarts by itself as soon as you are done here, or from the menu: Restart to Update.",
                    kind: .notice, for: 8)
            }
        }
        // The menu says what the restart is waiting for, so that it is
        // plain why nothing has happened yet.
        if let reason = waitingFor {
            updateItem.title = "Restart to Update (waits while \(reason))"
        } else {
            relaunch()
        }
    }

    /// The menu's Restart to Update. A running task is not cut off; any
    /// other window gives way, because the user asked.
    @objc private func restartToUpdate() {
        if taskRunning {
            overlay.show(
                "A task is running", detail: "ClawDive restarts with the new build when it ends.", kind: .notice,
                for: 6)
            return
        }
        relaunch()
    }

    /// Quits, and has the app on disk opened once this copy is gone.
    private func relaunch() {
        updateTimer?.invalidate()
        updateTimer = nil
        guard Relaunch.start(waitingFor: ProcessInfo.processInfo.processIdentifier, bundle: Bundle.main.bundlePath)
        else {
            overlay.show(
                "ClawDive could not restart itself", detail: "Quit it and open it again to use the new build.",
                kind: .problem, for: 10)
            return
        }
        NSApp.terminate(nil)
    }

    /// The app has no menu bar of its own, but the standard editing
    /// shortcuts only work where a menu defines them. Without this, a topic
    /// or a key could not be pasted into the settings window.
    private func buildMainMenu() {
        let main = NSMenu()

        let appItem = NSMenuItem()
        let app = NSMenu()
        let settingsItem = NSMenuItem(title: "Settings…", action: #selector(showSettings), keyEquivalent: ",")
        settingsItem.target = self
        app.addItem(settingsItem)
        app.addItem(.separator())
        app.addItem(NSMenuItem(title: "Quit ClawDive", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        appItem.submenu = app
        main.addItem(appItem)

        let fileItem = NSMenuItem()
        let file = NSMenu(title: "File")
        file.addItem(NSMenuItem(title: "Close Window", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w"))
        fileItem.submenu = file
        main.addItem(fileItem)

        let editItem = NSMenuItem()
        let edit = NSMenu(title: "Edit")
        edit.addItem(NSMenuItem(title: "Undo", action: Selector(("undo:")), keyEquivalent: "z"))
        edit.addItem(NSMenuItem(title: "Redo", action: Selector(("redo:")), keyEquivalent: "Z"))
        edit.addItem(.separator())
        edit.addItem(NSMenuItem(title: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x"))
        edit.addItem(NSMenuItem(title: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c"))
        edit.addItem(NSMenuItem(title: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v"))
        edit.addItem(NSMenuItem(title: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a"))
        editItem.submenu = edit
        main.addItem(editItem)

        NSApp.mainMenu = main
    }

    /// Shows the app's state in the menu bar as an icon. Template images
    /// follow the menu bar's own colour, light or dark.
    private func setMood(_ mood: Mood) {
        let (symbol, description): (String, String) = {
            switch mood {
            case .idle: return ("cursorarrow.rays", "ClawDive")
            case .working: return ("cursorarrow.motionlines", "ClawDive is working")
            case .problem: return ("exclamationmark.triangle", "ClawDive has a problem")
            }
        }()
        guard let button = statusItem.button else { return }
        if let image = NSImage(systemSymbolName: symbol, accessibilityDescription: description) {
            image.isTemplate = true
            button.image = image
            button.title = ""
        } else {
            // A system without that symbol still gets something to click.
            button.image = nil
            button.title = "ClawDive"
        }
        button.toolTip = description
    }

    private func buildMenu() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        setMood(.idle)

        let menu = NSMenu()
        menu.autoenablesItems = false
        stateItem.isEnabled = false
        menu.addItem(stateItem)
        menu.addItem(.separator())
        newTaskItem.target = self
        menu.addItem(newTaskItem)
        spokenTaskItem.target = self
        menu.addItem(spokenTaskItem)
        stopItem.target = self
        stopItem.isEnabled = false
        menu.addItem(stopItem)
        menu.addItem(.separator())
        recordItem.target = self
        menu.addItem(recordItem)
        savedTasksItem.submenu = NSMenu()
        menu.addItem(savedTasksItem)
        pauseScheduleItem.target = self
        pauseScheduleItem.state = schedulePaused ? .on : .off
        menu.addItem(pauseScheduleItem)
        showSavedTasks()
        updateItem.target = self
        updateItem.isHidden = true
        menu.addItem(updateItem)
        let lastTask = NSMenuItem(title: "Show Last Task", action: #selector(showLastTask), keyEquivalent: "")
        lastTask.target = self
        menu.addItem(lastTask)
        agentsItem.isHidden = true
        menu.addItem(agentsItem)
        let audit = NSMenuItem(title: "Audit Trail…", action: #selector(showAudit), keyEquivalent: "")
        audit.target = self
        menu.addItem(audit)
        menu.addItem(.separator())
        let settingsItem = NSMenuItem(title: "Settings…", action: #selector(showSettings), keyEquivalent: ",")
        settingsItem.target = self
        menu.addItem(settingsItem)
        let permissions = NSMenuItem(title: "Check Permissions…", action: #selector(showPermissions), keyEquivalent: "")
        permissions.target = self
        menu.addItem(permissions)
        checkUpdatesItem.target = self
        menu.addItem(checkUpdatesItem)
        menu.addItem(NSMenuItem(title: "Quit ClawDive", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        statusItem.menu = menu
    }

    private func setState(_ text: String) {
        stateItem.title = text
    }

    /// Registers the shortcut that opens the task window, in place of the
    /// one registered before, and shows it in the menu.
    private func register(_ shortcut: Shortcut) {
        // Releasing the old one unregisters it.
        hotKey = nil
        hotKey = HotKey(keyCode: shortcut.keyCode, modifiers: shortcut.modifiers) { [weak self] in
            self?.toggleComposer()
        }
        self.shortcut = shortcut
        newTaskItem.title = hotKey == nil
            ? "New Task…  (\(shortcut.label) could not be registered)"
            : "New Task…  \(shortcut.label)"
    }

    /// Registers the shortcut for a spoken task, or none.
    private func registerVoice(_ shortcut: Shortcut?) {
        voiceHotKey = nil
        guard let shortcut else {
            spokenTaskItem.title = "New Spoken Task…"
            return
        }
        voiceHotKey = HotKey(id: 2, keyCode: shortcut.keyCode, modifiers: shortcut.modifiers) { [weak self] in
            self?.toggleVoiceComposer()
        }
        spokenTaskItem.title = voiceHotKey == nil
            ? "New Spoken Task…  (\(shortcut.label) could not be registered)"
            : "New Spoken Task…  \(shortcut.label)"
    }

    // MARK: Permissions

    private func checkPermissions() {
        if !ScreenCapture.isPermitted {
            ScreenCapture.requestPermission()
        }
        if !InputDriver.isTrusted {
            // Shows the system prompt that leads to the Accessibility list.
            let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
            _ = AXIsProcessTrustedWithOptions(options)
        }
    }

    @objc private func showPermissions() {
        let screen = ScreenCapture.isPermitted ? "granted" : "NOT granted"
        let accessibility = InputDriver.isTrusted ? "granted" : "NOT granted"
        let alert = NSAlert()
        alert.messageText = "Permissions"
        alert.informativeText = """
            Screen Recording: \(screen)
            Accessibility: \(accessibility)

            Both are granted to ClawDive in System Settings › Privacy & Security. \
            Quit and reopen ClawDive after changing them.

            If a switch there is already on and this still says NOT granted, the switch \
            belongs to an earlier build of the app: macOS ties it to the app's signature, \
            and a rebuilt app has a new one. Reset removes the old entries so that macOS \
            asks again.
            """
        alert.addButton(withTitle: "OK")
        alert.addButton(withTitle: "Open Privacy Settings")
        alert.addButton(withTitle: "Reset…")
        NSApp.activate(ignoringOtherApps: true)
        switch alert.runModal() {
        case .alertSecondButtonReturn:
            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy") {
                NSWorkspace.shared.open(url)
            }
        case .alertThirdButtonReturn:
            resetPermissions()
        default:
            break
        }
    }

    /// Removes this app's entries from the Screen Recording and Accessibility
    /// lists. An entry left by an earlier build shows as switched on and
    /// grants nothing, and macOS does not ask again while it is there.
    private func resetPermissions() {
        let id = Bundle.main.bundleIdentifier ?? "dev.clawdive.app"
        let tool = EngineCLI(executable: URL(fileURLWithPath: "/usr/bin/tccutil"), environment: [:])
        let failed = ["ScreenCapture", "Accessibility"].filter { tool.run(["reset", $0, id]).status != 0 }
        let alert = NSAlert()
        if failed.isEmpty {
            alert.messageText = "Permissions were reset"
            alert.informativeText = """
                Quit ClawDive and open it again. macOS asks for Screen Recording and \
                Accessibility once more; allow both, then quit and reopen ClawDive a last time.
                """
        } else {
            alert.messageText = "The reset did not work"
            alert.informativeText = """
                In System Settings › Privacy & Security, select ClawDive under Screen Recording \
                and under Accessibility, remove it with the minus button, then reopen ClawDive.
                """
        }
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    // MARK: Updates

    /// Looks for a newer release by itself, where the user switched that
    /// on: a minute after the start, and then once a day.
    private func scheduleUpdateChecks() {
        updateCheckTimer?.invalidate()
        updateCheckTimer = nil
        guard updatesMode != "off" else { return }
        let timer = Timer(timeInterval: 60 * 60, repeats: true) { [weak self] _ in self?.checkForUpdatesIfDue() }
        RunLoop.main.add(timer, forMode: .common)
        updateCheckTimer = timer
        DispatchQueue.main.asyncAfter(deadline: .now() + 60) { [weak self] in self?.checkForUpdatesIfDue() }
    }

    private func checkForUpdatesIfDue() {
        guard updatesMode != "off" else { return }
        let last = UserDefaults.standard.object(forKey: Self.lastUpdateCheckKey) as? Date
        guard UpdateSchedule.isDue(last: last, now: Date()) else { return }
        checkForUpdates(byUser: false)
    }

    @objc private func checkForUpdatesFromMenu() {
        checkForUpdates(byUser: true)
    }

    /// Has the engine ask for the latest release. `byUser` says that the
    /// user asked just now, and is told whatever comes of it; a look the
    /// app makes by itself speaks up only when there is something newer.
    private func checkForUpdates(byUser: Bool) {
        guard !updating else { return }
        guard let cli = engineCLI() else {
            if byUser {
                overlay.show("The engine was not found", for: 5)
            }
            return
        }
        updating = true
        if byUser {
            overlay.show("Looking for a newer version…", kind: .working)
        }
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let asked = cli.run(["update", "check", "--json"], timeout: 40)
            DispatchQueue.main.async {
                guard let self else { return }
                self.updating = false
                UserDefaults.standard.set(Date(), forKey: Self.lastUpdateCheckKey)
                guard let found = UpdateFinding(output: asked.stdout) else {
                    let why = UpdateFinding.problem(output: asked.stdout) ?? asked.problem
                    self.settings.updateNote = "Could not look for a newer version: \(why)"
                    if byUser {
                        self.overlay.show("Could not look for a newer version", detail: why, kind: .problem, for: 10)
                    }
                    return
                }
                self.act(on: found, byUser: byUser)
            }
        }
    }

    private func act(on found: UpdateFinding, byUser: Bool) {
        guard found.newer else {
            settings.updateNote = "Up to date: this is \(found.current), and the latest release is \(found.latest)."
            checkUpdatesItem.title = "Check for Updates…"
            if byUser {
                overlay.show(
                    "ClawDive is up to date",
                    detail: "This is \(found.current). The latest release is \(found.latest).", kind: .done, for: 6)
            }
            return
        }
        settings.updateNote = "ClawDive \(found.latest) is available. This is \(found.current)."
        checkUpdatesItem.title = "Update to \(found.latest)…"
        if byUser {
            offer(found)
            return
        }
        if updatesMode == "install", found.installable {
            if waitingFor == nil {
                install(found, acceptNewSignature: false, byUser: false)
            } else {
                // Something is going on. The next look, in an hour, tries again.
                UserDefaults.standard.removeObject(forKey: Self.lastUpdateCheckKey)
            }
            return
        }
        tellOnce(
            found, detail: "Choose \"Update to \(found.latest)…\" in the menu to see what is new and install it.")
    }

    /// Says that a release is there, once for each release and not again
    /// with every daily look.
    private func tellOnce(_ found: UpdateFinding, detail: String) {
        guard UserDefaults.standard.string(forKey: Self.toldUpdateKey) != found.latest else { return }
        UserDefaults.standard.set(found.latest, forKey: Self.toldUpdateKey)
        overlay.show("ClawDive \(found.latest) is available", detail: detail, kind: .notice, for: 10)
    }

    /// Shows what was found and lets the user install it.
    private func offer(_ found: UpdateFinding) {
        let canInstall = found.installable && Bundle.main.bundleURL.pathExtension == "app"
        let alert = NSAlert()
        alert.messageText = "ClawDive \(found.latest) is available"
        var text = "This is \(found.current)."
        if !found.notes.isEmpty {
            text += "\n\n" + String(found.notes.prefix(1200))
        }
        if !canInstall {
            let why = found.notInstallable.isEmpty ? "" : ": \(found.notInstallable)"
            text += "\n\nClawDive cannot install it by itself\(why). The release's page has the download."
        }
        alert.informativeText = text
        let choices = (canInstall ? ["Install"] : []) + ["Open the Release's Page", "Later"]
        for choice in choices {
            alert.addButton(withTitle: choice)
        }
        let answer = runModal(alert)
        let order: [NSApplication.ModalResponse] = [
            .alertFirstButtonReturn, .alertSecondButtonReturn, .alertThirdButtonReturn,
        ]
        let index = order.firstIndex(of: answer) ?? choices.count - 1
        switch choices.indices.contains(index) ? choices[index] : "Later" {
        case "Install":
            install(found, acceptNewSignature: false, byUser: true)
        case "Open the Release's Page":
            if let url = URL(string: found.page), url.scheme == "https" {
                NSWorkspace.shared.open(url)
            }
        default:
            break
        }
    }

    /// Has the engine download the release, check it and put it in place
    /// of this app. The watch for a newer build then restarts the app
    /// with it, as after any build that replaces the one in use.
    private func install(_ found: UpdateFinding, acceptNewSignature: Bool, byUser: Bool) {
        guard !updating, let cli = engineCLI() else { return }
        guard !taskRunning else {
            if byUser {
                overlay.show(
                    "A task is running", detail: "Install the update when it has ended.", kind: .notice, for: 6)
            }
            return
        }
        updating = true
        if byUser {
            overlay.show("Downloading ClawDive \(found.latest)…", kind: .working)
        }
        let arguments = UpdateSchedule.installArguments(
            app: Bundle.main.bundlePath, acceptNewSignature: acceptNewSignature)
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let ran = cli.run(arguments, timeout: 900)
            DispatchQueue.main.async {
                guard let self else { return }
                self.updating = false
                let outcome = UpdateOutcome(output: ran.stdout)
                if let installed = outcome?.installed {
                    self.settings.updateNote = "ClawDive \(installed) is installed and starts when the app is idle."
                    self.checkUpdatesItem.title = "Check for Updates…"
                    var detail = "It restarts by itself as soon as nothing is in its way."
                    if outcome?.keepsPermissions == false {
                        detail += " macOS will ask for Screen Recording and Accessibility again."
                    }
                    self.overlay.show("ClawDive \(installed) is installed", detail: detail, kind: .done, for: 8)
                    return
                }
                let why = outcome?.error ?? ran.problem
                if outcome?.signedDifferently == true {
                    if byUser {
                        self.offerDespiteSignature(found, why: why)
                    } else {
                        self.tellOnce(
                            found,
                            detail: "It is signed differently from this app, so it was not installed by itself. "
                                + "Choose \"Update to \(found.latest)…\" in the menu.")
                    }
                    return
                }
                self.settings.updateNote = "ClawDive \(found.latest) could not be installed: \(why)"
                if byUser {
                    self.overlay.show("The update was not installed", detail: why, kind: .problem, for: 12)
                }
            }
        }
    }

    /// An update signed by someone else costs the app its permissions. The
    /// user is told what that means before it is installed all the same.
    private func offerDespiteSignature(_ found: UpdateFinding, why: String) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "ClawDive \(found.latest) is signed differently from this app"
        alert.informativeText = why.prefix(1).uppercased() + why.dropFirst() + "."
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Install Anyway")
        if runModal(alert) == .alertSecondButtonReturn {
            install(found, acceptNewSignature: true, byUser: true)
        }
    }

    // MARK: Settings

    @objc private func showSettings() {
        settingsWindow.show(settings)
    }

    /// The engine's command line, for reading and changing the settings.
    private func engineCLI() -> EngineCLI? {
        engineURL().map { EngineCLI(executable: $0, environment: engineEnvironment()) }
    }

    /// Starts the engine afresh so that it reads the changed settings. A
    /// running task is left to finish first.
    private func restartEngine() {
        if taskRunning {
            restartWhenIdle = true
            return
        }
        restartWhenIdle = false
        guard let engine, engine.isRunning else {
            startEngine()
            return
        }
        restarting = true
        engineReady = false
        setState("Restarting…")
        engine.terminate()
    }

    /// The first time tools are found that the user has not been asked
    /// about, the settings window opens on them. Nothing is used before the
    /// user has switched it on there.
    private func offerToolsOnce() {
        let key = "toolsOffered"
        guard !UserDefaults.standard.bool(forKey: key), let cli = engineCLI() else { return }
        DispatchQueue.global(qos: .utility).async {
            let listed = cli.run(["tools", "--json"])
            let text = listed.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            let tools = Wire.decode(text).map(ToolInfo.list(json:)) ?? []
            DispatchQueue.main.async {
                guard !tools.isEmpty, !tools.contains(where: \.inUse), !self.taskRunning else { return }
                UserDefaults.standard.set(true, forKey: key)
                self.settings.offeringTools = true
                self.settingsWindow.show(self.settings, tab: .tools)
            }
        }
    }

    // MARK: Engine

    /// Where the engine binary is: beside this executable in the app bundle,
    /// then `CLAWDIVE_ENGINE`, then where `cargo install` puts it.
    private func engineURL() -> URL? {
        let manager = FileManager.default
        var candidates: [URL] = []
        if let bundled = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("clawdive-engine") {
            candidates.append(bundled)
        }
        if let override = ProcessInfo.processInfo.environment["CLAWDIVE_ENGINE"], !override.isEmpty {
            candidates.append(URL(fileURLWithPath: override))
        }
        candidates.append(manager.homeDirectoryForCurrentUser.appendingPathComponent(".cargo/bin/clawdive"))
        return candidates.first { manager.isExecutableFile(atPath: $0.path) }
    }

    /// The environment for the engine: this app's own, plus `KEY=value`
    /// lines from `~/.config/clawdive/env`. An app started from Finder does
    /// not see variables set in a shell, so API keys can be put there.
    private func engineEnvironment() -> [String: String] {
        var environment = ProcessInfo.processInfo.environment
        guard let text = try? String(contentsOf: envFileURL, encoding: .utf8) else { return environment }
        for line in text.split(whereSeparator: \.isNewline) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty, !trimmed.hasPrefix("#"), let equals = trimmed.firstIndex(of: "=") else { continue }
            var name = String(trimmed[..<equals]).trimmingCharacters(in: .whitespaces)
            if name.hasPrefix("export ") {
                name = String(name.dropFirst("export ".count)).trimmingCharacters(in: .whitespaces)
            }
            var value = String(trimmed[trimmed.index(after: equals)...]).trimmingCharacters(in: .whitespaces)
            if value.count >= 2, let first = value.first, first == value.last, first == "\"" || first == "'" {
                value = String(value.dropFirst().dropLast())
            }
            if !name.isEmpty {
                environment[name] = value
            }
        }
        return environment
    }

    private func startEngine() {
        guard let url = engineURL() else {
            setState("Engine not found")
            setMood(.problem)
            report(problem: "The ClawDive engine was not found.",
                   detail: "Install it with `cargo install`, or set CLAWDIVE_ENGINE to its path.")
            return
        }
        let engine = EngineProcess(executable: url, arguments: ["engine"], environment: engineEnvironment())
        engine.onMessage = { [weak self] message in self?.handle(message) }
        engine.onExit = { [weak self] status in
            guard let self else { return }
            self.engineReady = false
            self.finishTask()
            if self.restarting {
                self.restarting = false
                self.startEngine()
                return
            }
            self.setMood(.problem)
            if self.stateItem.title.hasPrefix("Engine problem") { return }
            self.setState("Engine stopped (status \(status))")
        }
        do {
            try engine.start()
            self.engine = engine
        } catch {
            setState("Engine could not start")
            setMood(.problem)
            report(problem: "The ClawDive engine could not be started.", detail: error.localizedDescription)
        }
    }

    private func handle(_ message: JSONObject) {
        guard let engine, let type = message["type"] as? String else { return }
        // The frame around the screen follows what the task does with it.
        takeoverFrame.show(TakeoverSignal.after(message, showing: takeoverFrame.shown))
        // Everything that says how the task went is kept, for afterwards.
        if taskRunning, let line = TaskLog.line(for: message) {
            taskLog.note(line)
        }
        switch type {
        case "ready":
            guard (message["protocol"] as? NSNumber)?.intValue == Wire.protocolVersion else {
                setState("Engine problem: version mismatch")
                report(problem: "The engine speaks a different protocol version.",
                       detail: "Rebuild the app and the engine from the same source.")
                engine.terminate()
                return
            }
            engineReady = true
            // What this app can answer beyond the basic requests: what
            // control is at a screen position, which windows are on the
            // screen, and what text its last capture holds.
            // The last says that a task from another agent can be shown and
            // stopped here like one of the user's own.
            engine.send([
                "type": "hello",
                "can": ["inspect", "windows", "read_text", "focus", "page", "tree", "app", "agent_tasks"],
            ])
            // A newly started engine says anew whether it serves others.
            agentsItem.isHidden = true
            // `[app] screen_frame`: the frame around the screen while a
            // task works on it. An engine that does not say has it on.
            takeoverFrame.enabled = message["screen_frame"] as? Bool ?? true
            setMood(.idle)
            modelName = message["model"] as? String ?? "model unknown"
            setState("Ready · \(modelName)")
            // The version in use, for the settings window, and whether to
            // look for a newer one without being asked.
            settings.version = message["build"] as? String ?? (message["version"] as? String ?? "")
            updatesMode = message["updates"] as? String ?? "off"
            scheduleUpdateChecks()
            offerToolsOnce()
            // The shortcut from the config file, `[app] shortcut`.
            if let wire = message["shortcut"] as? JSONObject {
                if let chosen = Shortcut(wire: wire, layout: layout) {
                    if chosen != shortcut || hotKey == nil {
                        register(chosen)
                    }
                } else {
                    newTaskItem.title = "New Task…  \(shortcut.label) (the configured shortcut cannot be used)"
                }
            }
            // A spoken task: its shortcut, and what turns speech into text.
            voice = VoiceSettings(wire: message["voice"] as? JSONObject)
            registerVoice((message["voice_shortcut"] as? JSONObject).flatMap { Shortcut(wire: $0, layout: layout) })

        case "fatal":
            let error = message["error"] as? String ?? "unknown error"
            setState("Engine problem: see Settings")
            setMood(.problem)
            report(problem: "The engine could not start.", detail: error)

        case "capture":
            Task {
                do {
                    // The apps the user keeps private are left out of
                    // the image itself.
                    let withoutApps = message["without_apps"] as? [String] ?? []
                    let capture = try await ScreenCapture.captureMainDisplay(withoutApps: withoutApps)
                    engine.reply(to: message, [
                        "ok": true,
                        "image": capture.jpeg.base64EncodedString(),
                        "screen": ["w": capture.screenWidth, "h": capture.screenHeight],
                    ])
                } catch {
                    engine.reply(to: message, ["ok": false, "error": "screen capture failed: \(error.localizedDescription)"])
                }
            }

        case "perform":
            // The one place this app acts on the desktop.
            guard let object = message["action"] as? JSONObject, let action = DesktopAction(object), let input else {
                engine.reply(to: message, ["ok": false, "error": "the app does not understand this action"])
                return
            }
            lastPerform = Date()
            inputQueue.async {
                do {
                    try input.perform(action)
                    engine.reply(to: message, ["ok": true])
                } catch {
                    engine.reply(to: message, ["ok": false, "error": error.localizedDescription])
                }
                DispatchQueue.main.async { self.lastPerform = Date() }
            }

        case "focus":
            // Read only: whether the keyboard's focus is in a password
            // field, where the engine types nothing.
            inputQueue.async {
                if let field = ControlInspector.focusedField() {
                    var reply: JSONObject = ["ok": true, "secure": field.secure, "role": field.role]
                    // What Return or Space would press, so that the engine
                    // can ask before a key lands on a button that sends
                    // or deletes.
                    let targets = ControlInspector.keyTargets()
                    if let focused = targets.focused {
                        reply["focused"] = ["role": focused.role, "label": focused.label]
                    }
                    if let button = targets.defaultButton {
                        reply["default_button"] = ["role": button.role, "label": button.label]
                    }
                    engine.reply(to: message, reply)
                } else {
                    engine.reply(to: message, ["ok": false, "error": "the focused element could not be read"])
                }
            }

        case "tree":
            // Read only: the window in front as a tree of its elements,
            // from which the engine can work without a screenshot. No tree
            // is an answer too; the engine then works from screenshots.
            inputQueue.async {
                if let tree = WindowOutline.inFront() {
                    engine.reply(to: message, tree.wire)
                } else {
                    engine.reply(to: message, ["ok": false, "error": "the window in front could not be read"])
                }
            }

        case "app":
            // Read only: which app a name stands for, so that the engine
            // can hold it to the user's lists, which may name an app by
            // its identifier, before it has the app opened. The same
            // lookup decides what `open_app` opens. No identifier is an
            // answer too: the name stands for no app found here.
            let name = message["name"] as? String ?? ""
            inputQueue.async {
                if let app = InstalledApps.find(name), !app.bundle.isEmpty {
                    engine.reply(to: message, ["ok": true, "bundle": app.bundle, "name": app.name])
                } else {
                    engine.reply(to: message, ["ok": true])
                }
            }

        case "page":
            // Read only: the address of the page the browser in front
            // shows, which the engine holds to the user's list of sites.
            // No address is an answer too: no browser is in front, or it
            // does not say.
            inputQueue.async {
                if let address = PageAddress.inFront() {
                    engine.reply(to: message, ["ok": true, "address": address])
                } else {
                    engine.reply(to: message, ["ok": true])
                }
            }

        case "windows":
            // Read only: where the windows are, so that the engine can
            // black out those of the user's private apps.
            inputQueue.async {
                if let windows = WindowList.onScreen() {
                    engine.reply(to: message, ["ok": true, "windows": windows.map(\.wire)])
                } else {
                    engine.reply(to: message, ["ok": false, "error": "the list of windows could not be read"])
                }
            }

        case "read_text":
            // Read only, and on this Mac: the text in the last capture,
            // so that the engine can black out lines that hold a secret.
            guard let capture = ScreenCapture.last else {
                engine.reply(to: message, ["ok": false, "error": "there is no capture to read"])
                return
            }
            if !TextReader.isWarm {
                overlay.show(
                    "Getting ready to check the screen for secrets. The first time after an install this can "
                        + "take a minute.", for: 60)
            }
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let lines = try TextReader.lines(
                        in: capture.image, screenWidth: capture.screenWidth, screenHeight: capture.screenHeight)
                    engine.reply(to: message, ["ok": true, "lines": lines.map(\.wire)])
                } catch {
                    engine.reply(to: message, ["ok": false, "error": "the text could not be read: \(error.localizedDescription)"])
                }
            }

        case "inspect":
            // Read only: what is under a position the engine is about to
            // click. Off the main thread, because the app that owns the
            // control may take a moment to answer.
            guard let x = (message["x"] as? NSNumber)?.intValue, let y = (message["y"] as? NSNumber)?.intValue else {
                engine.reply(to: message, ["ok": false, "error": "the request has no position"])
                return
            }
            inputQueue.async {
                if let control = ControlInspector.control(atX: x, y: y) {
                    engine.reply(to: message, ["ok": true, "role": control.role, "label": control.label])
                } else {
                    engine.reply(to: message, ["ok": false, "error": "nothing readable at that position"])
                }
            }

        case "confirm":
            // The dialog runs from the run loop, not from inside this
            // message handler, so that further engine messages, a `cancel`
            // among them, are still delivered while it is up.
            let id = (message["id"] as? NSNumber)?.intValue
            openConfirmID = id
            RunLoop.main.perform(inModes: [.common]) { [weak self] in
                guard let self else { return }
                let approved = self.confirm(message)
                // If the engine withdrew the question meanwhile, it was
                // answered elsewhere and no reply is wanted.
                guard self.openConfirmID == id else { return }
                self.openConfirmID = nil
                self.taskLog.note(approved ? "    the user allowed it" : "    the user declined it")
                engine.reply(to: message, ["approved": approved])
            }

        case "cancel":
            // The question was answered on the user's phone, or timed out.
            if let id = (message["id"] as? NSNumber)?.intValue, id == openConfirmID {
                openConfirmID = nil
                NSApp.abortModal()
                overlay.show("Answered on your phone", for: 4)
            }

        case "ask":
            RunLoop.main.perform(inModes: [.common]) { [weak self] in
                guard let self else { return }
                let answer = self.ask(message["question"] as? String ?? "")
                engine.reply(to: message, ["answer": answer ?? NSNull()])
            }

        case "agents":
            // Whether the engine serves other agents, and where. An open
            // port is something the user should be able to see.
            if message["serving"] as? Bool == true {
                let address = message["address"] as? String ?? ""
                agentsItem.title = "Serving other agents at \(address)"
                agentsItem.isHidden = false
            } else {
                agentsItem.isHidden = true
                overlay.show(
                    "Other agents are not served", detail: message["error"] as? String ?? "", kind: .problem, for: 12)
            }

        case "begin":
            // A task from another agent, which the engine runs through
            // this app. It begins only if nothing of the user's own is
            // under way; from then on it is shown and stopped like theirs.
            let task = message["task"] as? String ?? ""
            if taskRunning {
                engine.reply(to: message, ["ok": false, "error": "A task is already running."])
            } else if recorder != nil {
                engine.reply(to: message, ["ok": false, "error": "A task is being recorded."])
            } else {
                taskRunning = true
                taskLog.begin(task: task)
                taskLog.note("from another agent")
                setMood(.working)
                stopItem.isEnabled = true
                overlay.show("A task from another agent", detail: task, kind: .working)
                engine.reply(to: message, ["ok": true])
            }

        case "step":
            let number = (message["number"] as? NSNumber)?.intValue ?? 0
            let action = message["action"] as? String ?? ""
            // What the agent does, and below it the model's own sentence
            // on what the step is for.
            overlay.show("\(number) · \(action)", detail: message["note"] as? String ?? "", kind: .working)

        case "result":
            if message["ok"] as? Bool == false {
                overlay.show("That did not work", detail: message["text"] as? String ?? "", kind: .problem)
            }

        case "models":
            // Which model does which job in the task that is starting, as
            // the engine has just read it from the settings. The log used
            // to name the model the engine was started with, which could
            // be another one by now, and was not always the one that did
            // the work.
            if let model = message["model"] as? String, !model.isEmpty {
                modelName = model
            }
            if let text = message["text"] as? String, !text.isEmpty {
                taskLog.note(text)
            }

        case "info":
            let text = message["text"] as? String ?? ""
            overlay.show(text, kind: text.hasPrefix("paused") ? .paused : .notice, for: 8)

        case "finished":
            finishTask()
            taskLog.end()
            var text = message["text"] as? String ?? ""
            let outcome = message["outcome"] as? String ?? ""
            var prefix = outcome == "done" ? "Done" : outcome == "stopped" ? "Stopped" : "Did not finish"
            var kind: StatusOverlay.Kind = outcome == "done" ? .done : outcome == "stopped" ? .notice : .problem
            // The agent's own word that it did not get there is not a "Done".
            let admitted = "Not achieved:"
            if outcome == "done", text.hasPrefix(admitted) {
                prefix = "Not achieved"
                kind = .problem
                text = String(text.dropFirst(admitted.count)).trimmingCharacters(in: .whitespaces)
            }
            // Nor is a result that a check of it did not confirm.
            let unconfirmed = "Not confirmed."
            if outcome == "done", text.hasPrefix(unconfirmed) {
                prefix = "Not confirmed"
                kind = .problem
                text = String(text.dropFirst(unconfirmed.count)).trimmingCharacters(in: .whitespaces)
            }
            if kind == .problem {
                text += text.isEmpty ? "" : "\n"
                text += "What it tried is in the menu: Show Last Task."
            }
            // A longer answer stays up longer: it is all the user sees of it.
            let reading = min(max(12, Double(text.count) / 12), 40)
            overlay.show(prefix, detail: text, kind: kind, for: reading)
            if let usage = message["usage"] as? JSONObject, let lines = usage["summary"] as? [String], let last = lines.last {
                setState(last)
            }

        default:
            // Event types added later are ignored, as the protocol asks.
            break
        }
    }

    // MARK: Tasks

    @objc private func showComposer() {
        composer.show()
    }

    private func toggleComposer() {
        if composer.isVisible {
            dictation?.cancel()
            dictation = nil
            composer.hide()
        } else {
            composer.show()
        }
    }

    // MARK: A spoken task

    @objc private func showVoiceComposer() {
        dictation?.cancel()
        composer.show(listening: true)
        let session = Dictation(settings: voice)
        dictation = session
        session.onText = { [weak self] text in
            guard let self, self.dictation === session else { return }
            self.composer.setText(text)
        }
        session.onLevel = { [weak self] level in
            guard let self, self.dictation === session else { return }
            self.composer.setLevel(level)
        }
        // A pause after speech ends the recording, as Return does, but
        // never runs the task: the text is shown first.
        session.onPause = { [weak self] in
            guard let self, self.dictation === session else { return }
            self.finishListening(run: false)
        }
        session.onEnded = { [weak self] problem in
            guard let self, self.dictation === session else { return }
            if let problem {
                // Recognition gave up. What was understood stays to be edited.
                session.cancel()
                self.dictation = nil
                self.composer.setMode(.typing)
                self.overlay.show(problem.localizedDescription, kind: .problem, for: 8)
            } else {
                // The longest time is over: as if the user had stopped it.
                self.finishListening(run: false)
            }
        }
        session.start { [weak self] problem in
            guard let self, self.dictation === session, let problem else { return }
            self.dictation = nil
            self.composer.setMode(.typing)
            self.overlay.show(problem.localizedDescription, kind: .problem, for: 10)
        }
    }

    /// The user began to type while the window was listening. With macOS's
    /// recognition the words so far stay and listening ends. With a model
    /// nothing has been written down yet, and writing it down now would
    /// replace what the user is typing, so the recording is dropped.
    private func typedWhileListening() {
        if voice.engine == .model {
            dictation?.cancel()
            dictation = nil
            composer.setMode(.typing)
        } else {
            finishListening(run: false)
        }
    }

    /// The voice shortcut opens the window listening. Pressed again while it
    /// listens, it ends the listening as Return does.
    private func toggleVoiceComposer() {
        if composer.isVisible, composer.mode == .listening {
            finishListening(run: true)
        } else {
            showVoiceComposer()
        }
    }

    /// Ends the listening. With macOS's recognition the words are already
    /// in the window, which the user has been watching, and `run` starts
    /// the task. With a model the recording is turned into text first and
    /// shown: that text has not been seen yet, so it never runs unseen.
    private func finishListening(run: Bool) {
        guard let session = dictation else { return }
        dictation = nil
        let recording = session.stop()
        guard voice.engine == .model else {
            composer.setMode(.review)
            let task = composer.text
            if run, !task.isEmpty {
                composer.hide()
                start(task)
            }
            return
        }
        guard let recording, let cli = engineCLI() else {
            composer.setMode(.typing)
            overlay.show(recording == nil ? "Nothing was recorded." : "The engine was not found.", for: 5)
            return
        }
        composer.setMode(.transcribing)
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("clawdive-\(UUID().uuidString).wav")
        DispatchQueue.global(qos: .userInitiated).async {
            var result = EngineCLI.Output(status: -1, stdout: "", stderr: "the recording could not be saved")
            if (try? recording.write(to: file, options: .atomic)) != nil {
                result = cli.run(["transcribe", file.path], timeout: 90)
                try? FileManager.default.removeItem(at: file)
            }
            DispatchQueue.main.async {
                guard self.composer.isVisible, self.composer.mode == .transcribing else { return }
                self.composer.setMode(.review)
                if result.succeeded {
                    self.composer.setText(result.stdout.trimmingCharacters(in: .whitespacesAndNewlines))
                } else {
                    self.overlay.show(
                        "What you said could not be written down", detail: result.problem, kind: .problem, for: 10)
                }
            }
        }
    }

    /// Starts a task. `unwatched` says that nobody asked for it just now:
    /// it started by itself, on its schedule. The engine then has the
    /// result checked before it reports it as done.
    private func start(_ task: String, unwatched: Bool = false) {
        guard let engine, engineReady else {
            overlay.show("The engine is not running", for: 5)
            return
        }
        guard !taskRunning else {
            overlay.show("A task is already running. Press Esc twice to stop it.", for: 5)
            return
        }
        guard recorder == nil else {
            overlay.show("A task is being recorded. Stop the recording first.", for: 5)
            return
        }
        taskRunning = true
        taskLog.begin(task: task)
        setMood(.working)
        stopItem.isEnabled = true
        overlay.show("Starting…", kind: .working)
        engine.send(["type": "run", "task": task, "unwatched": unwatched])
    }

    private func finishTask() {
        let wasRunning = taskRunning
        taskRunning = false
        // Whatever ended the task, the screen is the user's again.
        takeoverFrame.show(.none)
        stopItem.isEnabled = false
        if wasRunning {
            setMood(.idle)
        }
        if restartWhenIdle {
            restartEngine()
        }
    }

    @objc private func stopTask() {
        guard taskRunning else { return }
        overlay.show("Stopping…", kind: .working)
        engine?.send(["type": "stop"])
    }

    /// Tells the engine that the user is using the mouse or keyboard
    /// themselves, so that it waits with its next action.
    ///
    /// Not every event is the user's: the agent's own carry a mark, and
    /// the pointer may still be settling right after the agent moved it.
    /// Input that answers one of this app's dialogs is not a takeover.
    private func noteUserInput(_ event: NSEvent) {
        guard taskRunning, !modalOpen, let engine else { return }
        if event.cgEvent?.getIntegerValueField(.eventSourceUserData) == InputDriver.eventTag { return }
        let now = Date()
        guard now.timeIntervalSince(lastPerform) > 0.3, now.timeIntervalSince(lastModal) > 1.5,
              now.timeIntervalSince(lastUserInputReport) > 0.5
        else { return }
        lastUserInputReport = now
        engine.send(["type": "user_input"])
    }

    private func noteKeyDown(_ event: NSEvent) {
        guard taskRunning || countingDown != nil, event.keyCode == UInt16(kVK_Escape) else { return }
        // Ignore Escape presses the agent itself made.
        if event.cgEvent?.getIntegerValueField(.eventSourceUserData) == InputDriver.eventTag { return }
        let now = Date()
        if now.timeIntervalSince(lastEscape) < 0.6 {
            // Twice in quick succession: stop what runs, or what is about to.
            if countingDown != nil {
                skipScheduledStart()
            } else {
                stopTask()
            }
        }
        lastEscape = now
    }

    // MARK: Talking to the user

    /// Shows a modal alert in front of everything, then gives focus back to
    /// the app that had it, so the agent's next action lands where it should.
    private func runModal(_ alert: NSAlert) -> NSApplication.ModalResponse {
        let previous = NSWorkspace.shared.frontmostApplication
        overlay.hide()
        NSApp.activate(ignoringOtherApps: true)
        modalOpen = true
        let response = alert.runModal()
        modalOpen = false
        lastModal = Date()
        if let previous, previous.processIdentifier != ProcessInfo.processInfo.processIdentifier {
            previous.activate(options: [])
            // Let the switch happen before the engine sends the next action.
            RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        }
        return response
    }

    /// Asks whether an action may run. Only a click on Allow approves; the
    /// default button, Return and Escape all decline.
    private func confirm(_ request: JSONObject) -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Allow this action?"
        var text = request["action"] as? String ?? ""
        if let reason = request["reason"] as? String {
            text += "\n\nAsked because \(reason)."
        }
        if let note = request["note"] as? String, !note.isEmpty {
            text += "\n\nThe model says: \(note)"
        }
        // A site or an app that is on none of the user's lists can be put
        // on the list from here, so that it is not asked about again.
        let listing = Listing(request: request)
        if let listing {
            text += "\n\nAllow lets it through for this task. \(listing.explanation)"
        }
        alert.informativeText = text
        alert.addButton(withTitle: "Deny")
        alert.addButton(withTitle: "Allow")
        if listing != nil {
            alert.addButton(withTitle: "Always Allow")
        }
        switch runModal(alert) {
        case .alertSecondButtonReturn:
            return true
        case .alertThirdButtonReturn:
            if let listing { remember(listing) }
            return true
        default:
            return false
        }
    }

    /// Puts what the user chose to always allow on their lists, through the
    /// engine's own commands, and has the engine read the lists again once
    /// the task is over. The task that is running has the user's yes already.
    private func remember(_ listing: Listing) {
        guard let cli = engineCLI() else {
            taskLog.note("    could not be put on the list: the engine was not found")
            return
        }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var problems: [String] = []
            for command in listing.commands {
                let output = cli.run(command)
                if !output.succeeded { problems.append(output.problem) }
            }
            DispatchQueue.main.async {
                guard let self else { return }
                if problems.isEmpty {
                    self.taskLog.note("    put on the list for good: \(listing.names)")
                    self.restartEngine()
                } else {
                    self.taskLog.note("    could not be put on the list: \(problems.joined(separator: "; "))")
                    self.overlay.show(
                        "Not saved", detail: "\(listing.names) could not be put on your list: "
                            + problems.joined(separator: "; "), kind: .problem, for: 8)
                }
            }
        }
    }

    private func ask(_ question: String) -> String? {
        let alert = NSAlert()
        alert.messageText = "ClawDive asks"
        alert.informativeText = question
        // The answer goes to the model like any other text, and the field
        // sits right where a question about a password appears.
        let caution = NSTextField(wrappingLabelWithString:
            "Your answer is sent to the model. Do not type a password or a code here.")
        caution.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        caution.textColor = .secondaryLabelColor
        caution.frame = NSRect(x: 0, y: 0, width: 320, height: 30)
        let field = NSTextField(frame: NSRect(x: 0, y: 36, width: 320, height: 24))
        let below = NSView(frame: NSRect(x: 0, y: 0, width: 320, height: 60))
        below.addSubview(caution)
        below.addSubview(field)
        alert.accessoryView = below
        alert.addButton(withTitle: "OK")
        alert.addButton(withTitle: "Skip")
        alert.window.initialFirstResponder = field
        guard runModal(alert) == .alertFirstButtonReturn else { return nil }
        // OK with nothing typed is an answer too: "done", after a request
        // to do something by hand. Only Skip leaves the question open.
        let answer = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        return answer.isEmpty ? "OK" : answer
    }

    private func report(problem: String, detail: String) {
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = problem
        alert.informativeText = detail
        alert.addButton(withTitle: "OK")
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }
}
