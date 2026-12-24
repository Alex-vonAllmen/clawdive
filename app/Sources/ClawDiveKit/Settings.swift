import Foundation

/// The engine's command line. The settings window reads and changes the
/// config file through it, so that only the engine has to understand the
/// file, and every change gets the engine's own checks.
public struct EngineCLI {
    /// What a command printed and how it ended.
    public struct Output: Equatable {
        public let status: Int32
        public let stdout: String
        public let stderr: String

        public init(status: Int32, stdout: String, stderr: String) {
            self.status = status
            self.stdout = stdout
            self.stderr = stderr
        }

        public var succeeded: Bool { status == 0 }

        /// The last line of what went wrong, without the `error:` in front.
        public var problem: String {
            let line = stderr.split(whereSeparator: \.isNewline).last.map(String.init) ?? "the engine gave no reason"
            return line.hasPrefix("error: ") ? String(line.dropFirst("error: ".count)) : line
        }
    }

    public let executable: URL
    public let environment: [String: String]

    public init(executable: URL, environment: [String: String]) {
        self.executable = executable
        self.environment = environment
    }

    /// Filled in by one thread and read by another after it has finished.
    private final class Collected: @unchecked Sendable {
        var data = Data()
    }

    /// Runs the engine with `arguments` and waits for it, for at most
    /// `timeout` seconds. Call it off the main thread.
    ///
    /// `input` is handed to the engine on its standard input. That is how
    /// a secret reaches it: an argument would show in the list of running
    /// processes.
    public func run(_ arguments: [String], input: String? = nil, timeout: TimeInterval = 30) -> Output {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = environment
        let (out, err) = (Pipe(), Pipe())
        process.standardOutput = out
        process.standardError = err
        let typed = input.map { _ in Pipe() }
        process.standardInput = typed ?? FileHandle.nullDevice
        do {
            try process.run()
        } catch {
            return Output(status: -1, stdout: "", stderr: error.localizedDescription)
        }
        if let typed, let input {
            let writing = typed.fileHandleForWriting
            try? writing.write(contentsOf: Data(input.utf8))
            try? writing.close()
        }
        // Both pipes are read as the process writes, so that it never
        // stalls on a full one.
        let (printed, complained) = (Collected(), Collected())
        let reading = DispatchGroup()
        DispatchQueue.global().async(group: reading) {
            printed.data = out.fileHandleForReading.readDataToEndOfFile()
        }
        DispatchQueue.global().async(group: reading) {
            complained.data = err.fileHandleForReading.readDataToEndOfFile()
        }
        if reading.wait(timeout: .now() + timeout) == .timedOut {
            process.terminate()
            _ = reading.wait(timeout: .now() + 2)
            return Output(status: -1, stdout: "", stderr: "the engine did not answer in time")
        }
        process.waitUntilExit()
        return Output(
            status: process.terminationStatus,
            stdout: String(decoding: printed.data, as: UTF8.self),
            stderr: String(decoding: complained.data, as: UTF8.self))
    }
}

/// A named starting point for a model's settings.
public struct ModelPreset: Equatable, Identifiable {
    public let name: String
    public let title: String
    /// The preset's own model, or empty where the user has to name one.
    public let model: String
    /// The environment variable its API key is read from, or empty.
    public let apiKeyEnv: String

    public var id: String { name }
}

/// A place that turns a recording of speech into text, with what it takes
/// to reach it. Any server with OpenAI's `audio/transcriptions` endpoint
/// works; these are the ones the settings window offers by name.
public struct VoiceService: Equatable, Identifiable {
    public let name: String
    public let title: String
    /// The API root, as `[models.voice] base_url` has it.
    public let server: String
    /// A model that is known to transcribe there.
    public let model: String
    /// The name its API key is kept under, or empty if it needs none.
    public let keyEnv: String

    public var id: String { name }

    public static let all = [
        VoiceService(
            name: "ollama", title: "Ollama, on this Mac", server: "http://localhost:11434/v1",
            model: "lfm3-audio:2b", keyEnv: ""),
        VoiceService(
            name: "openrouter", title: "OpenRouter", server: "https://openrouter.ai/api/v1",
            model: "openai/gpt-4o-mini-transcribe", keyEnv: "OPENROUTER_API_KEY"),
        VoiceService(
            name: "openai", title: "OpenAI", server: "https://api.openai.com/v1",
            model: "gpt-4o-mini-transcribe", keyEnv: "OPENAI_API_KEY"),
    ]

    /// The service at `server`, if it is one of the named ones.
    public static func at(_ server: String) -> VoiceService? {
        func plain(_ address: String) -> String {
            var address = address.trimmingCharacters(in: .whitespaces).lowercased()
            while address.hasSuffix("/") { address.removeLast() }
            return address.replacingOccurrences(of: "://127.0.0.1:", with: "://localhost:")
        }
        return all.first { plain($0.server) == plain(server) }
    }
}

/// The settings the window shows, as read from `clawdive config --json`.
public struct SettingsSnapshot: Equatable {
    public var file = ""
    /// Why the config cannot be used as it is, if it cannot.
    public var problem: String?
    public var presets: [ModelPreset] = []

    /// The preset the model's settings come from, or empty if none matches.
    public var modelPreset = ""
    public var modelName = ""
    public var apiKeyEnv = ""
    /// How the model names a position on the screen: "image_pixels" or
    /// "normalized_1000". Most models are right in only one of the two.
    public var coordinates = "image_pixels"
    /// The built-in tools: reading the web and saving from it, whether a
    /// download is asked about, and running AppleScript.
    public var builtinWeb = true
    public var downloadAsks = true
    public var builtinAppleScript = true
    public var commanderEnabled = false
    public var commanderPreset = ""
    public var commanderModel = ""
    /// A model of its own for finding positions on the screen: the screen
    /// model then names what it wants to click, and this one finds it.
    public var pointerEnabled = false
    public var pointerPreset = ""
    public var pointerModel = ""
    public var pointerCoordinates = "image_pixels"

    public var shortcut = "ctrl+alt+c"
    /// Whether the app looks for a newer release by itself: "off",
    /// "check" or "install".
    public var updates = "off"
    /// How far one task may go: steps, and dollars (0 for no limit).
    public var maxSteps = 40
    public var maxCost = 0.0
    public var confirm = "risky"
    public var typing = "paste"

    public var ask = "screen"
    public var ntfyServer = "https://ntfy.sh"
    /// The user's name for the phone that answers, for the approval log.
    public var ntfyDevice = ""
    /// Whether the app serves other agents itself, over the Model Context
    /// Protocol, and the address it does so on.
    public var agentsInApp = false
    public var agentsListen = "127.0.0.1:7777"
    /// Whether the agent that started a task may answer its approval
    /// prompts, beside the screen and the phone.
    public var agentMayApprove = false
    /// Whether a frame is drawn around the screen while a task has it.
    public var screenFrame = true
    public var ntfyTopic = ""
    public var timeoutSecs = 300

    public var redact = true
    public var patterns: [String] = []
    /// Apps whose windows are kept out of screenshots.
    public var privateApps: [String] = []
    /// Black out text on the screen that looks like a secret.
    public var redactScreen = true

    /// Web sites used without a question, sites never used, and what
    /// happens with every other site: "ask", "allow" or "block".
    public var sitesAllow: [String] = []
    public var sitesBlock: [String] = []
    public var sitesUnlisted = "ask"
    /// Apps used for everything, apps only looked around in, apps never
    /// used, and what happens with every other app.
    public var appsFull: [String] = []
    public var appsRead: [String] = []
    public var appsNever: [String] = []
    public var appsUnlisted = "ask"

    /// What turns a spoken task into text: "apple" or "model".
    public var voiceEngine = "apple"
    /// The language spoken, as a locale; empty for the Mac's own.
    public var voiceLanguage = ""
    /// With "apple": never let the recording leave this Mac.
    public var voiceOnDeviceOnly = true
    /// Whether the config names a model for voice.
    public var hasVoiceModel = false
    /// The voice model, `[models.voice]`: where it is served, what it is
    /// called there, and the name its key is kept under (empty for none).
    public var voiceServer = ""
    public var voiceModel = ""
    public var voiceKeyEnv = ""

    /// The named service the voice model is served by, or empty.
    public var voiceService: String {
        VoiceService.at(voiceServer)?.name ?? ""
    }

    /// Fills in what a newly chosen voice service brings with it. A model
    /// name the user typed is kept unless it belonged to the service left.
    public mutating func chooseVoiceService(_ name: String) {
        guard let chosen = VoiceService.all.first(where: { $0.name == name }), chosen.name != voiceService else {
            return
        }
        let left = VoiceService.at(voiceServer)
        if voiceModel.isEmpty || voiceModel == left?.model || left == nil {
            voiceModel = chosen.model
        }
        voiceServer = chosen.server
        voiceKeyEnv = chosen.keyEnv
    }

    public init() {}

    /// Reads the engine's description. `nil` if it is not one.
    public init?(json: JSONObject) {
        guard let config = json["config"] as? JSONObject else { return nil }
        func section(_ name: String) -> JSONObject {
            config[name] as? JSONObject ?? [:]
        }
        func text(_ object: JSONObject, _ key: String, _ fallback: String = "") -> String {
            object[key] as? String ?? fallback
        }
        file = json["file"] as? String ?? ""
        problem = json["problem"] as? String
        presets = (json["presets"] as? [JSONObject] ?? []).compactMap { preset in
            guard let name = preset["name"] as? String else { return nil }
            return ModelPreset(
                name: name, title: text(preset, "title", name), model: text(preset, "model"),
                apiKeyEnv: text(preset, "api_key_env"))
        }

        let model = section("model")
        modelPreset = json["model_preset"] as? String ?? ""
        modelName = text(model, "model")
        apiKeyEnv = text(model, "api_key_env")
        coordinates = text(model, "coordinates", coordinates)
        let builtins = section("builtins")
        builtinWeb = (builtins["web"] as? NSNumber)?.boolValue ?? builtinWeb
        downloadAsks = (builtins["download_asks"] as? NSNumber)?.boolValue ?? downloadAsks
        builtinAppleScript = (builtins["applescript"] as? NSNumber)?.boolValue ?? builtinAppleScript
        if let commander = section("models")["commander"] as? JSONObject {
            commanderEnabled = true
            commanderPreset = json["commander_preset"] as? String ?? ""
            commanderModel = text(commander, "model")
        }

        shortcut = text(section("app"), "shortcut", shortcut)
        updates = text(section("app"), "updates", updates)
        let agent = section("agent")
        confirm = text(agent, "confirm", confirm)
        maxSteps = (agent["max_steps"] as? NSNumber)?.intValue ?? maxSteps
        maxCost = (agent["max_cost"] as? NSNumber)?.doubleValue ?? maxCost
        typing = text(agent, "typing", typing)

        let agents = section("mcp")
        agentsInApp = (agents["in_app"] as? NSNumber)?.boolValue ?? agentsInApp
        agentsListen = text(agents, "listen", agentsListen)
        agentMayApprove = (agents["agent_may_approve"] as? NSNumber)?.boolValue ?? agentMayApprove
        screenFrame = (section("app")["screen_frame"] as? NSNumber)?.boolValue ?? screenFrame
        if let pointer = section("models")["pointer"] as? JSONObject {
            pointerEnabled = true
            pointerPreset = json["pointer_preset"] as? String ?? ""
            pointerModel = text(pointer, "model")
            pointerCoordinates = text(pointer, "coordinates", pointerCoordinates)
        }
        let approval = section("approval")
        ask = text(approval, "ask", ask)
        timeoutSecs = (approval["timeout_secs"] as? NSNumber)?.intValue ?? timeoutSecs
        let ntfy = approval["ntfy"] as? JSONObject ?? [:]
        ntfyServer = text(ntfy, "server", ntfyServer)
        ntfyDevice = text(ntfy, "device")
        ntfyTopic = text(ntfy, "topic")

        let privacy = section("privacy")
        redact = (privacy["redact"] as? NSNumber)?.boolValue ?? redact
        patterns = privacy["patterns"] as? [String] ?? []
        privateApps = privacy["private_apps"] as? [String] ?? []
        redactScreen = (privacy["redact_screen"] as? NSNumber)?.boolValue ?? redactScreen

        let sites = section("sites")
        sitesAllow = sites["allow"] as? [String] ?? []
        sitesBlock = sites["block"] as? [String] ?? []
        sitesUnlisted = text(sites, "unlisted", sitesUnlisted)
        let apps = section("apps")
        appsFull = apps["full"] as? [String] ?? []
        appsRead = apps["read"] as? [String] ?? []
        appsNever = apps["never"] as? [String] ?? []
        appsUnlisted = text(apps, "unlisted", appsUnlisted)

        let voice = section("voice")
        voiceEngine = text(voice, "engine", voiceEngine)
        voiceLanguage = text(voice, "language")
        voiceOnDeviceOnly = (voice["on_device_only"] as? NSNumber)?.boolValue ?? voiceOnDeviceOnly
        if let model = section("models")["voice"] as? JSONObject {
            hasVoiceModel = true
            voiceServer = text(model, "base_url")
            voiceModel = text(model, "model")
            voiceKeyEnv = text(model, "api_key_env")
        }
    }

    /// The preset with this name.
    public func preset(_ name: String) -> ModelPreset? {
        presets.first { $0.name == name }
    }

    /// The arguments for `clawdive set` that turn `old` into these settings,
    /// or `nil` if nothing changed. Only what changed is named, so that
    /// whatever else is in the file stays as the user wrote it.
    public func arguments(changingFrom old: SettingsSnapshot) -> [String]? {
        var arguments = ["set"]
        var set: JSONObject = [:]

        if modelPreset != old.modelPreset, !modelPreset.isEmpty {
            // A preset replaces the model's settings, so its name goes with it.
            arguments += ["--model-preset", modelPreset]
            set["model.model"] = modelName
        } else if modelName != old.modelName {
            set["model.model"] = modelName
        }
        if commanderEnabled {
            if !old.commanderEnabled || commanderPreset != old.commanderPreset {
                arguments += ["--commander-preset", commanderPreset.isEmpty ? "anthropic" : commanderPreset]
                set["models.commander.model"] = commanderModel
            } else if commanderModel != old.commanderModel {
                set["models.commander.model"] = commanderModel
            }
        } else if old.commanderEnabled {
            set["models.commander"] = NSNull()
        }
        if pointerEnabled {
            if !old.pointerEnabled || pointerPreset != old.pointerPreset {
                // A preset replaces the whole section, so the model's name
                // and its coordinate system go in after it.
                arguments += ["--pointer-preset", pointerPreset.isEmpty ? "anthropic" : pointerPreset]
                set["models.pointer.model"] = pointerModel
                set["models.pointer.coordinates"] = pointerCoordinates
            } else {
                if pointerModel != old.pointerModel { set["models.pointer.model"] = pointerModel }
                if pointerCoordinates != old.pointerCoordinates {
                    set["models.pointer.coordinates"] = pointerCoordinates
                }
            }
        } else if old.pointerEnabled {
            set["models.pointer"] = NSNull()
        }

        // A new service brings its own coordinate system with it; the
        // choice is only written when it is the one thing that changed.
        if coordinates != old.coordinates, modelPreset == old.modelPreset {
            set["model.coordinates"] = coordinates
        }
        if builtinWeb != old.builtinWeb { set["builtins.web"] = builtinWeb }
        if downloadAsks != old.downloadAsks { set["builtins.download_asks"] = downloadAsks }
        if builtinAppleScript != old.builtinAppleScript { set["builtins.applescript"] = builtinAppleScript }
        if shortcut != old.shortcut { set["app.shortcut"] = shortcut }
        if updates != old.updates { set["app.updates"] = updates }
        if confirm != old.confirm { set["agent.confirm"] = confirm }
        if maxSteps != old.maxSteps { set["agent.max_steps"] = max(maxSteps, 1) }
        if maxCost != old.maxCost { set["agent.max_cost"] = max(maxCost, 0) }
        if typing != old.typing { set["agent.typing"] = typing }
        // The phone's details before the choice to use it, which needs them.
        if ntfyServer != old.ntfyServer { set["approval.ntfy.server"] = ntfyServer }
        if ntfyDevice != old.ntfyDevice {
            set["approval.ntfy.device"] = ntfyDevice.trimmingCharacters(in: .whitespaces)
        }
        if agentsInApp != old.agentsInApp { set["mcp.in_app"] = agentsInApp }
        if agentsListen != old.agentsListen {
            set["mcp.listen"] = agentsListen.trimmingCharacters(in: .whitespaces)
        }
        if agentMayApprove != old.agentMayApprove { set["mcp.agent_may_approve"] = agentMayApprove }
        if screenFrame != old.screenFrame { set["app.screen_frame"] = screenFrame }
        if ntfyTopic != old.ntfyTopic { set["approval.ntfy.topic"] = ntfyTopic }
        if ask != old.ask { set["approval.ask"] = ask }
        if timeoutSecs != old.timeoutSecs { set["approval.timeout_secs"] = timeoutSecs }
        if redact != old.redact { set["privacy.redact"] = redact }
        if patterns != old.patterns { set["privacy.patterns"] = patterns }
        if privateApps != old.privateApps { set["privacy.private_apps"] = privateApps }
        if redactScreen != old.redactScreen { set["privacy.redact_screen"] = redactScreen }
        if sitesAllow != old.sitesAllow { set["sites.allow"] = sitesAllow }
        if sitesBlock != old.sitesBlock { set["sites.block"] = sitesBlock }
        if sitesUnlisted != old.sitesUnlisted { set["sites.unlisted"] = sitesUnlisted }
        if appsFull != old.appsFull { set["apps.full"] = appsFull }
        if appsRead != old.appsRead { set["apps.read"] = appsRead }
        if appsNever != old.appsNever { set["apps.never"] = appsNever }
        if appsUnlisted != old.appsUnlisted { set["apps.unlisted"] = appsUnlisted }
        // The voice model before the choice to use it, which needs it. A
        // half-filled one is left out, and the engine then says what is missing.
        let voiceModelChanged = voiceServer != old.voiceServer || voiceModel != old.voiceModel
            || voiceKeyEnv != old.voiceKeyEnv
        let (server, name) = (voiceServer.trimmingCharacters(in: .whitespaces), voiceModel.trimmingCharacters(in: .whitespaces))
        if voiceModelChanged, !server.isEmpty, !name.isEmpty {
            if !old.hasVoiceModel { set["models.voice.provider"] = "openai" }
            set["models.voice.base_url"] = server
            set["models.voice.model"] = name
            set["models.voice.api_key_env"] = voiceKeyEnv.trimmingCharacters(in: .whitespaces)
        }
        if voiceEngine != old.voiceEngine { set["voice.engine"] = voiceEngine }
        if voiceLanguage != old.voiceLanguage { set["voice.language"] = voiceLanguage }
        if voiceOnDeviceOnly != old.voiceOnDeviceOnly { set["voice.on_device_only"] = voiceOnDeviceOnly }

        if !set.isEmpty {
            guard let json = Wire.encode(set) else { return nil }
            arguments += ["--json", json]
        }
        return arguments.count > 1 ? arguments : nil
    }
}

/// A command-line tool found on this Mac, and what ClawDive may do with it.
public struct ToolInfo: Equatable, Identifiable {
    public let name: String
    public let about: String
    public let path: String
    /// Whether the tool has commands that only read.
    public let canReadFreely: Bool
    /// What those commands are, in words.
    public let readsInWords: String
    /// Whether ClawDive may use the tool at all.
    public var inUse: Bool
    /// Whether its reading commands run without asking.
    public var readsFreely: Bool

    public var id: String { name }

    /// Reads the tools from `clawdive tools --json`.
    public static func list(json: JSONObject) -> [ToolInfo] {
        (json["found"] as? [JSONObject] ?? []).compactMap { tool in
            guard let name = tool["name"] as? String else { return nil }
            return ToolInfo(
                name: name,
                about: tool["about"] as? String ?? "",
                path: tool["path"] as? String ?? "",
                canReadFreely: (tool["can_read_freely"] as? NSNumber)?.boolValue ?? false,
                readsInWords: tool["reads_in_words"] as? String ?? "",
                inUse: (tool["in_use"] as? NSNumber)?.boolValue ?? false,
                readsFreely: (tool["reads_freely"] as? NSNumber)?.boolValue ?? false)
        }
    }

    /// The arguments for `clawdive tools` that turn `old` into this, or
    /// `nil` if nothing changed.
    public func arguments(changingFrom old: ToolInfo) -> [String]? {
        if inUse == old.inUse, readsFreely == old.readsFreely || !inUse {
            return nil
        }
        if !inUse {
            return ["tools", "--remove", name]
        }
        return ["tools", "--allow", name] + (readsFreely && canReadFreely ? ["--read-freely"] : [])
    }
}

/// The file the app reads environment variables from, `~/.config/clawdive/env`.
/// An app started from the Finder does not see what a shell sets, so an API
/// key has to come from here.
public enum EnvFile {
    /// `text` with `name` set to `value`: its line is replaced if there is
    /// one, added if not. Other lines stay as they are.
    public static func setting(_ name: String, to value: String, in text: String) -> String {
        var lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        if lines.last == "" {
            lines.removeLast()
        }
        let line = "\(name)=\(value)"
        let names = [name + "=", "export " + name + "="]
        if let index = lines.firstIndex(where: { existing in
            let trimmed = existing.trimmingCharacters(in: .whitespaces)
            return names.contains { trimmed.hasPrefix($0) }
        }) {
            lines[index] = line
        } else {
            lines.append(line)
        }
        return lines.joined(separator: "\n") + "\n"
    }

    /// `text` without the lines that set `name`.
    public static func removing(_ name: String, from text: String) -> String {
        let names = [name + "=", "export " + name + "="]
        let kept = text.split(separator: "\n", omittingEmptySubsequences: false).filter { line in
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            return !names.contains { trimmed.hasPrefix($0) }
        }
        return kept.joined(separator: "\n")
    }

    /// Takes `name` out of the file at `url`, if the file has it. A key
    /// that has moved to the Keychain must not linger here: this app hands
    /// the file's values to the engine as variables, and a variable wins
    /// over the Keychain.
    public static func remove(_ name: String, from url: URL) throws {
        guard let before = try? String(contentsOf: url, encoding: .utf8) else { return }
        let after = removing(name, from: before)
        if after != before {
            try after.write(to: url, atomically: false, encoding: .utf8)
        }
    }

    /// Writes `name=value` into the file at `url`, readable by its owner
    /// alone.
    public static func write(_ name: String, _ value: String, to url: URL) throws {
        let manager = FileManager.default
        try manager.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let before = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
        let after = setting(name, to: value, in: before)
        if !manager.fileExists(atPath: url.path) {
            manager.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o600])
        }
        try after.write(to: url, atomically: false, encoding: .utf8)
        try manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }
}
