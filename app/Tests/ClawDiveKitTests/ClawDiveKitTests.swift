import AppKit
import CoreText
import XCTest
@testable import ClawDiveKit

final class WireTests: XCTestCase {
    func testDecodesOnlyObjects() {
        XCTAssertEqual(Wire.decode(#"{"type":"ready","protocol":1}"#)?["type"] as? String, "ready")
        XCTAssertNil(Wire.decode("[1,2]"))
        XCTAssertNil(Wire.decode("not json"))
        XCTAssertNil(Wire.decode(""))
    }

    func testEncodesOnOneLine() throws {
        let line = try XCTUnwrap(Wire.encode(["type": "run", "task": "line one\nline two — Zürich"]))
        XCTAssertFalse(line.contains("\n"))
        let back = try XCTUnwrap(Wire.decode(line))
        XCTAssertEqual(back["task"] as? String, "line one\nline two — Zürich")
    }

    func testLineBufferJoinsChunksAndSkipsBlankLines() {
        var buffer = LineBuffer()
        XCTAssertEqual(buffer.append(Data(#"{"a":"#.utf8)), [])
        XCTAssertEqual(buffer.append(Data("1}\n\n{\"b\":2}\n{\"c\"".utf8)), [#"{"a":1}"#, #"{"b":2}"#])
        XCTAssertEqual(buffer.append(Data(":3}\n".utf8)), [#"{"c":3}"#])
        XCTAssertEqual(buffer.append(Data()), [])
    }

    func testLineBufferKeepsMultibyteTextIntact() {
        var buffer = LineBuffer()
        let bytes = Array("{\"t\":\"café\"}\n".utf8)
        // Split in the middle of the two-byte "é".
        let cut = bytes.firstIndex(of: 0xC3)! + 1
        XCTAssertEqual(buffer.append(Data(bytes[..<cut])), [])
        XCTAssertEqual(buffer.append(Data(bytes[cut...])), ["{\"t\":\"café\"}"])
    }
}

final class DesktopActionTests: XCTestCase {
    private func action(_ json: String) -> DesktopAction? {
        Wire.decode(json).flatMap(DesktopAction.init)
    }

    func testPointerActions() {
        XCTAssertEqual(
            action(#"{"action":"click","x":641,"y":401,"button":"left","count":1}"#),
            .click(x: 641, y: 401, button: .left, count: 1))
        XCTAssertEqual(
            action(#"{"action":"click","x":1,"y":2,"button":"right","count":2}"#),
            .click(x: 1, y: 2, button: .right, count: 2))
        XCTAssertEqual(action(#"{"action":"move","x":5,"y":6}"#), .move(x: 5, y: 6))
        XCTAssertEqual(
            action(#"{"action":"drag","x":1,"y":2,"to_x":3,"to_y":4}"#),
            .drag(fromX: 1, fromY: 2, toX: 3, toY: 4))
        XCTAssertEqual(
            action(#"{"action":"scroll","x":1,"y":2,"dx":0,"dy":-3}"#),
            .scroll(x: 1, y: 2, dx: 0, dy: -3))
    }

    func testKeysAndText() {
        XCTAssertEqual(
            action(#"{"action":"key","keys":"cmd+shift+4","modifiers":["cmd","shift"],"key":{"char":"4"}}"#),
            .key(modifiers: [.command, .shift], key: .character("4")))
        XCTAssertEqual(
            action(#"{"action":"key","keys":"return","modifiers":[],"key":{"named":"return","mac_key_code":36}}"#),
            .key(modifiers: [], key: .named(name: "return", keyCode: 36)))
        XCTAssertEqual(
            action(#"{"action":"type","text":"Zürich","method":"paste"}"#), .type(text: "Zürich", paste: true))
        XCTAssertEqual(action(#"{"action":"type","text":"a","method":"keys"}"#), .type(text: "a", paste: false))
        XCTAssertEqual(action(#"{"action":"open_app","app":"Notes"}"#), .openApp(name: "Notes"))
    }

    func testMalformedActionsAreRefused() {
        let bad = [
            #"{"action":"click","x":1}"#,
            #"{"action":"click","x":1,"y":2,"count":9}"#,
            #"{"action":"click","x":1,"y":2,"button":"side"}"#,
            #"{"action":"key","modifiers":["hyper"],"key":{"char":"a"}}"#,
            #"{"action":"key","modifiers":[],"key":{"char":"ab"}}"#,
            #"{"action":"key","modifiers":[],"key":{"named":"return"}}"#,
            #"{"action":"key","modifiers":[],"key":{"named":"return","mac_key_code":999}}"#,
            #"{"action":"type"}"#,
            #"{"action":"open_app","app":"-a"}"#,
            #"{"action":"open_app","app":""}"#,
            #"{"action":"launch_missiles"}"#,
            #"{"x":1,"y":2}"#,
        ]
        for json in bad {
            XCTAssertNil(action(json), json)
        }
    }
}

final class KeyMapTests: XCTestCase {
    func testUSLayout() throws {
        XCTAssertEqual(try XCTUnwrap(KeyMap.usKeyStroke(for: "a")).code, 0x00)
        XCTAssertEqual(try XCTUnwrap(KeyMap.usKeyStroke(for: "V")).code, 0x09)
        XCTAssertFalse(try XCTUnwrap(KeyMap.usKeyStroke(for: "v")).shift)
        let question = try XCTUnwrap(KeyMap.usKeyStroke(for: "?"))
        XCTAssertEqual(question.code, 0x2C)
        XCTAssertTrue(question.shift)
        XCTAssertNil(KeyMap.usKeyStroke(for: "é"))
    }
}

final class EngineProcessTests: XCTestCase {
    /// A stand-in engine: announces itself, then echoes one line back.
    func testExchangesLinesWithAChildProcess() throws {
        let script = #"printf '%s\n' '{"type":"ready","protocol":1}'; IFS= read -r line; printf '%s\n' "$line""#
        let engine = EngineProcess(
            executable: URL(fileURLWithPath: "/bin/sh"), arguments: ["-c", script],
            callbackQueue: DispatchQueue(label: "test.engine"))

        let ready = expectation(description: "ready")
        let echoed = expectation(description: "echo")
        let exited = expectation(description: "exit")
        engine.onMessage = { message in
            switch message["type"] as? String {
            case "ready":
                ready.fulfill()
                engine.reply(to: ["type": "capture", "id": 7], ["ok": true, "text": "Zürich"])
            case "reply":
                XCTAssertEqual((message["id"] as? NSNumber)?.intValue, 7)
                XCTAssertEqual(message["ok"] as? Bool, true)
                XCTAssertEqual(message["text"] as? String, "Zürich")
                echoed.fulfill()
            default:
                XCTFail("unexpected message \(message)")
            }
        }
        engine.onExit = { status in
            XCTAssertEqual(status, 0)
            exited.fulfill()
        }
        try engine.start()
        wait(for: [ready, echoed, exited], timeout: 10)
    }

    func testMissingExecutableThrows() {
        let engine = EngineProcess(executable: URL(fileURLWithPath: "/nonexistent/clawdive-engine"), arguments: [])
        XCTAssertThrowsError(try engine.start())
    }
}

final class ShortcutTests: XCTestCase {
    // Carbon's modifier masks.
    private let command: UInt32 = 0x0100
    private let shift: UInt32 = 0x0200
    private let option: UInt32 = 0x0800
    private let control: UInt32 = 0x1000

    private func shortcut(_ json: String, layout: [Character: KeyStroke] = [:]) -> Shortcut? {
        Wire.decode(json).flatMap { Shortcut(wire: $0, layout: layout) }
    }

    func testReadsTheEnginesForm() {
        let standard = shortcut(
            #"{"action":"key","keys":"ctrl+alt+c","modifiers":["alt","ctrl"],"key":{"char":"c"}}"#)
        XCTAssertEqual(standard, Shortcut.standard)
        XCTAssertEqual(standard?.keyCode, 8)
        XCTAssertEqual(standard?.modifiers, control | option)
        XCTAssertEqual(standard?.label, "⌃⌥C")

        let space = shortcut(
            #"{"action":"key","keys":"cmd+shift+space","modifiers":["cmd","shift"],"key":{"named":"space","mac_key_code":49}}"#)
        XCTAssertEqual(space?.keyCode, 49)
        XCTAssertEqual(space?.modifiers, command | shift)
        XCTAssertEqual(space?.label, "⇧⌘Space")

        let function = shortcut(
            #"{"action":"key","keys":"alt+f5","modifiers":["alt"],"key":{"named":"f5","mac_key_code":96}}"#)
        XCTAssertEqual(function?.keyCode, 96)
        XCTAssertEqual(function?.label, "⌥F5")
    }

    func testALetterMeansTheKeyLabelledWithIt() {
        // On a QWERTZ keyboard "z" sits where a US keyboard has "y".
        let json = #"{"action":"key","keys":"ctrl+alt+z","modifiers":["alt","ctrl"],"key":{"char":"z"}}"#
        XCTAssertEqual(shortcut(json, layout: ["z": (code: 0x10, shift: false)])?.keyCode, 0x10)
        // Without a layout, the US position.
        XCTAssertEqual(shortcut(json)?.keyCode, 0x06)
    }

    func testRefusesWhatCannotBeASystemWideShortcut() {
        // A bare key and Shift alone would take a key away from typing.
        XCTAssertNil(shortcut(#"{"action":"key","modifiers":[],"key":{"char":"c"}}"#))
        XCTAssertNil(shortcut(#"{"action":"key","modifiers":["shift"],"key":{"char":"c"}}"#))
        // fn is not offered for system-wide shortcuts.
        XCTAssertNil(shortcut(#"{"action":"key","modifiers":["fn","ctrl"],"key":{"char":"c"}}"#))
        // Not a key at all, and a character no keyboard here has.
        XCTAssertNil(shortcut(#"{"action":"type","text":"c"}"#))
        XCTAssertNil(shortcut(#"{"action":"key","modifiers":["ctrl"],"key":{"char":"é"}}"#))
        XCTAssertNil(shortcut(#"{"modifiers":["ctrl"],"key":{"char":"c"}}"#))
    }
}

final class SettingsTests: XCTestCase {
    private let described = #"""
        {"file": "/Users/x/.config/clawdive/config.toml", "exists": true, "problem": null,
         "model_preset": "anthropic", "commander_preset": null,
         "presets": [{"name": "anthropic", "title": "Anthropic (Claude)", "model": "claude-opus-5-5", "api_key_env": "ANTHROPIC_API_KEY"},
                     {"name": "openai", "title": "OpenAI", "model": "", "api_key_env": "OPENAI_API_KEY"}],
         "config": {"model": {"model": "claude-opus-5-5", "api_key_env": "ANTHROPIC_API_KEY"},
                    "models": {"commander": null},
                    "app": {"shortcut": "ctrl+alt+c"},
                    "agent": {"confirm": "risky", "typing": "paste"},
                    "approval": {"ask": "screen", "timeout_secs": 300, "ntfy": {"server": "https://ntfy.sh", "topic": ""}},
                    "privacy": {"redact": true, "patterns": [], "private_apps": ["1Password", "Passwords"], "redact_screen": true},
                    "voice": {"engine": "apple", "language": "de-CH", "on_device_only": true}}}
        """#

    private func snapshot() throws -> SettingsSnapshot {
        try XCTUnwrap(Wire.decode(described.replacingOccurrences(of: "\n", with: " ")).flatMap(SettingsSnapshot.init(json:)))
    }

    private func changes(_ arguments: [String]?) throws -> JSONObject {
        let arguments = try XCTUnwrap(arguments)
        let index = try XCTUnwrap(arguments.firstIndex(of: "--json"))
        return try XCTUnwrap(Wire.decode(arguments[index + 1]))
    }

    func testReadsTheEnginesDescription() throws {
        let settings = try snapshot()
        XCTAssertEqual(settings.modelPreset, "anthropic")
        XCTAssertEqual(settings.modelName, "claude-opus-5-5")
        XCTAssertEqual(settings.apiKeyEnv, "ANTHROPIC_API_KEY")
        XCTAssertFalse(settings.commanderEnabled)
        XCTAssertEqual(settings.shortcut, "ctrl+alt+c")
        XCTAssertEqual(settings.confirm, "risky")
        XCTAssertEqual(settings.ask, "screen")
        XCTAssertEqual(settings.timeoutSecs, 300)
        XCTAssertTrue(settings.redact)
        XCTAssertEqual(settings.privateApps, ["1Password", "Passwords"])
        XCTAssertTrue(settings.redactScreen)
        XCTAssertNil(settings.problem)
        XCTAssertEqual(settings.presets.map(\.name), ["anthropic", "openai"])
        XCTAssertEqual(settings.preset("openai")?.apiKeyEnv, "OPENAI_API_KEY")
        XCTAssertNil(SettingsSnapshot(json: ["file": "x"]))
    }

    func testNamesOnlyWhatChanged() throws {
        let saved = try snapshot()
        XCTAssertNil(saved.arguments(changingFrom: saved))

        var draft = saved
        draft.confirm = "always"
        draft.redact = false
        draft.patterns = ["ACC-\\d+"]
        let arguments = try XCTUnwrap(draft.arguments(changingFrom: saved))
        XCTAssertEqual(Array(arguments.prefix(2)), ["set", "--json"])
        let set = try changes(arguments)
        XCTAssertEqual(set.keys.sorted(), ["agent.confirm", "privacy.patterns", "privacy.redact"])
        XCTAssertEqual(set["agent.confirm"] as? String, "always")
        XCTAssertEqual(set["privacy.redact"] as? Bool, false)
        XCTAssertEqual(set["privacy.patterns"] as? [String], ["ACC-\\d+"])
    }

    func testTheCoordinateSystemAndTheBuiltInToolsAreSavedOnlyWhenChanged() throws {
        let saved = try snapshot()
        XCTAssertEqual(saved.coordinates, "image_pixels")
        XCTAssertTrue(saved.builtinWeb && saved.downloadAsks && saved.builtinAppleScript)
        var draft = saved
        draft.coordinates = "normalized_1000"
        draft.downloadAsks = false
        draft.builtinAppleScript = false
        let set = try changes(draft.arguments(changingFrom: saved))
        XCTAssertEqual(set.keys.sorted(), ["builtins.applescript", "builtins.download_asks", "model.coordinates"])
        XCTAssertEqual(set["model.coordinates"] as? String, "normalized_1000")
        XCTAssertEqual(set["builtins.download_asks"] as? Bool, false)

        // A new service replaces the model's settings, its coordinate
        // system among them, so an old choice is not written over it.
        draft = saved
        draft.modelPreset = "openai"
        draft.coordinates = "normalized_1000"
        let other = try changes(draft.arguments(changingFrom: saved))
        XCTAssertNil(other["model.coordinates"])
    }

    func testTheLimitsOfATaskAreSavedOnlyWhenChanged() throws {
        let saved = try snapshot()
        var draft = saved
        draft.maxSteps = 80
        draft.maxCost = 1.5
        let set = try changes(draft.arguments(changingFrom: saved))
        XCTAssertEqual(set.keys.sorted(), ["agent.max_cost", "agent.max_steps"])
        XCTAssertEqual((set["agent.max_steps"] as? NSNumber)?.intValue, 80)
        XCTAssertEqual((set["agent.max_cost"] as? NSNumber)?.doubleValue ?? 0, 1.5, accuracy: 0.0001)
        // Nonsense is not written: a task has at least one step and no negative cost.
        draft.maxSteps = 0
        draft.maxCost = -3
        let fixed = try changes(draft.arguments(changingFrom: saved))
        XCTAssertEqual((fixed["agent.max_steps"] as? NSNumber)?.intValue, 1)
        XCTAssertEqual((fixed["agent.max_cost"] as? NSNumber)?.doubleValue, 0)
    }

    func testPrivacySettingsAreSavedOnlyWhenChanged() throws {
        let saved = try snapshot()
        var draft = saved
        draft.privateApps = ["1Password", "Passwords", "Signal"]
        draft.redactScreen = false
        let set = try changes(draft.arguments(changingFrom: saved))
        XCTAssertEqual(set.keys.sorted(), ["privacy.private_apps", "privacy.redact_screen"])
        XCTAssertEqual(set["privacy.private_apps"] as? [String], ["1Password", "Passwords", "Signal"])
        XCTAssertEqual(set["privacy.redact_screen"] as? Bool, false)
    }

    func testVoiceSettingsAreReadAndSavedOnlyWhenChanged() throws {
        let saved = try snapshot()
        XCTAssertEqual(saved.voiceEngine, "apple")
        XCTAssertEqual(saved.voiceLanguage, "de-CH")
        XCTAssertTrue(saved.voiceOnDeviceOnly)
        XCTAssertFalse(saved.hasVoiceModel)
        var draft = saved
        draft.voiceEngine = "model"
        draft.voiceLanguage = ""
        let set = try changes(draft.arguments(changingFrom: saved))
        XCTAssertEqual(set.keys.sorted(), ["voice.engine", "voice.language"])
        XCTAssertEqual(set["voice.engine"] as? String, "model")
        XCTAssertEqual(set["voice.language"] as? String, "")
    }

    func testAVoiceModelIsChosenByServiceAndSavedWithTheChoiceToUseIt() throws {
        let saved = try snapshot()
        XCTAssertEqual(saved.voiceService, "")
        var draft = saved
        draft.voiceEngine = "model"
        draft.chooseVoiceService("ollama")
        XCTAssertEqual(draft.voiceServer, "http://localhost:11434/v1")
        XCTAssertEqual(draft.voiceModel, "lfm3-audio:2b")
        XCTAssertEqual(draft.voiceKeyEnv, "")
        XCTAssertEqual(draft.voiceService, "ollama")
        var set = try changes(draft.arguments(changingFrom: saved))
        XCTAssertEqual(set["voice.engine"] as? String, "model")
        XCTAssertEqual(set["models.voice.provider"] as? String, "openai")
        XCTAssertEqual(set["models.voice.base_url"] as? String, "http://localhost:11434/v1")
        XCTAssertEqual(set["models.voice.model"] as? String, "lfm3-audio:2b")
        XCTAssertEqual(set["models.voice.api_key_env"] as? String, "")

        // Another service brings its own model and key name; a model the
        // user typed is kept.
        draft.chooseVoiceService("openrouter")
        XCTAssertEqual(draft.voiceModel, "openai/gpt-4o-mini-transcribe")
        XCTAssertEqual(draft.voiceKeyEnv, "OPENROUTER_API_KEY")
        draft.voiceModel = "openai/whisper-large-v3-turbo"
        draft.chooseVoiceService("openai")
        XCTAssertEqual(draft.voiceModel, "openai/whisper-large-v3-turbo")
        XCTAssertEqual(draft.voiceServer, "https://api.openai.com/v1")

        // The same server written another way is still recognised.
        XCTAssertEqual(VoiceService.at("http://127.0.0.1:11434/v1/")?.name, "ollama")
        XCTAssertNil(VoiceService.at("http://speech.local:8000/v1"))

        // A half-filled model is not sent: the engine then says what is missing.
        var half = saved
        half.voiceEngine = "model"
        half.voiceServer = "http://speech.local:8000/v1"
        set = try changes(half.arguments(changingFrom: saved))
        XCTAssertEqual(set.keys.sorted(), ["voice.engine"])

        // An existing voice model is read, and only what changed is written.
        var whole = try XCTUnwrap(Wire.decode(described.replacingOccurrences(of: "\n", with: " ")))
        var config = try XCTUnwrap(whole["config"] as? JSONObject)
        var models = config["models"] as? JSONObject ?? [:]
        models["voice"] = [
            "base_url": "https://openrouter.ai/api/v1", "model": "openai/gpt-4o-mini-transcribe",
            "api_key_env": "OPENROUTER_API_KEY",
        ] as JSONObject
        config["models"] = models
        whole["config"] = config
        let existing = try XCTUnwrap(SettingsSnapshot(json: whole))
        XCTAssertTrue(existing.hasVoiceModel)
        XCTAssertEqual(existing.voiceService, "openrouter")
        var edited = existing
        edited.voiceModel = "mistralai/voxtral-mini-transcribe"
        set = try changes(edited.arguments(changingFrom: existing))
        XCTAssertEqual(set["models.voice.model"] as? String, "mistralai/voxtral-mini-transcribe")
        XCTAssertNil(set["models.voice.provider"])
    }

    func testAModelIsChangedByPresetAndACommanderIsAddedAndRemoved() throws {
        let saved = try snapshot()
        var draft = saved
        draft.modelPreset = "openai"
        draft.modelName = "gpt-6-luna"
        draft.commanderEnabled = true
        draft.commanderPreset = "anthropic"
        draft.commanderModel = "claude-haiku-5-5"
        let arguments = try XCTUnwrap(draft.arguments(changingFrom: saved))
        XCTAssertEqual(Array(arguments.prefix(5)), ["set", "--model-preset", "openai", "--commander-preset", "anthropic"])
        let set = try changes(arguments)
        XCTAssertEqual(set["model.model"] as? String, "gpt-6-luna")
        XCTAssertEqual(set["models.commander.model"] as? String, "claude-haiku-5-5")

        // Only the commander's model changed: no preset is applied again.
        var renamed = draft
        renamed.commanderModel = "claude-sonnet-5-5"
        XCTAssertEqual(try XCTUnwrap(renamed.arguments(changingFrom: draft)).first { $0.hasPrefix("--") }, "--json")
        XCTAssertEqual(try changes(renamed.arguments(changingFrom: draft)).keys.sorted(), ["models.commander.model"])

        // Switched off, the section is removed.
        var without = draft
        without.commanderEnabled = false
        XCTAssertTrue(try changes(without.arguments(changingFrom: draft))["models.commander"] is NSNull)
    }

    func testToolsAreAllowedAndRemovedOneByOne() {
        let json = Wire.decode(#"""
            {"found": [{"name": "gog", "about": "Google Workspace.", "path": "/opt/homebrew/bin/gog", "in_use": false,
                        "can_read_freely": true, "reads_freely": false, "reads_in_words": "searching mail"},
                       {"name": "memo", "about": "Apple Notes.", "path": "/usr/local/bin/memo", "in_use": true,
                        "can_read_freely": false, "reads_freely": false, "reads_in_words": ""}],
             "by_hand": []}
            """#.replacingOccurrences(of: "\n", with: " ")) ?? [:]
        let tools = ToolInfo.list(json: json)
        XCTAssertEqual(tools.map(\.name), ["gog", "memo"])
        XCTAssertEqual(tools[0].readsInWords, "searching mail")
        XCTAssertNil(tools[0].arguments(changingFrom: tools[0]))

        var gog = tools[0]
        gog.inUse = true
        XCTAssertEqual(gog.arguments(changingFrom: tools[0]), ["tools", "--allow", "gog"])
        var reading = gog
        reading.readsFreely = true
        XCTAssertEqual(reading.arguments(changingFrom: gog), ["tools", "--allow", "gog", "--read-freely"])
        XCTAssertEqual(gog.arguments(changingFrom: reading), ["tools", "--allow", "gog"])

        var memo = tools[1]
        memo.inUse = false
        XCTAssertEqual(memo.arguments(changingFrom: tools[1]), ["tools", "--remove", "memo"])
        // A tool that is not in use has nothing to change about its reading.
        var unused = tools[0]
        unused.readsFreely = true
        XCTAssertNil(unused.arguments(changingFrom: tools[0]))
    }

    func testAnAPIKeyReplacesItsOwnLineAndLeavesTheOthers() throws {
        XCTAssertEqual(EnvFile.setting("A", to: "1", in: ""), "A=1\n")
        XCTAssertEqual(EnvFile.setting("B", to: "2", in: "# keys\nA=1\n"), "# keys\nA=1\nB=2\n")
        XCTAssertEqual(EnvFile.setting("A", to: "9", in: "A=1\nB=2\n"), "A=9\nB=2\n")
        XCTAssertEqual(EnvFile.setting("A", to: "9", in: "export A=1\nAB=2"), "A=9\nAB=2\n")

        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent("clawdive/env")
        try EnvFile.write("OPENAI_API_KEY", "sk-test", to: file)
        try EnvFile.write("PATH", "/usr/bin", to: file)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "OPENAI_API_KEY=sk-test\nPATH=/usr/bin\n")
        let mode = try FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? NSNumber
        XCTAssertEqual(mode?.intValue, 0o600)
    }

    func testTheEngineIsRunAndItsComplaintIsPassedOn() {
        let shell = EngineCLI(executable: URL(fileURLWithPath: "/bin/sh"), environment: [:])
        let fine = shell.run(["-c", "echo out; echo 'warning' >&2"])
        XCTAssertTrue(fine.succeeded)
        XCTAssertEqual(fine.stdout, "out\n")
        let failed = shell.run(["-c", "echo 'saved nothing' >&2; echo 'error: no model selected' >&2; exit 1"])
        XCTAssertFalse(failed.succeeded)
        XCTAssertEqual(failed.problem, "no model selected")
        let slow = shell.run(["-c", "sleep 30"], timeout: 1)
        XCTAssertFalse(slow.succeeded)
        XCTAssertEqual(slow.problem, "the engine did not answer in time")
        // What is handed over on standard input arrives, and the engine
        // sees the end of it.
        let cat = EngineCLI(executable: URL(fileURLWithPath: "/bin/cat"), environment: [:])
        XCTAssertEqual(cat.run([], input: "sk-secret\n").stdout, "sk-secret\n")
        XCTAssertEqual(cat.run([]).stdout, "")
        // A key that moved to the Keychain is taken out of the old file.
        XCTAssertEqual(EnvFile.removing("A_KEY", from: "X=1\nA_KEY=old\nexport A_KEY=older\nA_KEY_2=keep\n"), "X=1\nA_KEY_2=keep\n")
        XCTAssertEqual(EnvFile.removing("A_KEY", from: "X=1\n"), "X=1\n")
        let missing = EngineCLI(executable: URL(fileURLWithPath: "/nonexistent/engine"), environment: [:]).run([])
        XCTAssertFalse(missing.succeeded)
    }
}

final class ShortcutTextTests: XCTestCase {
    func testAShortcutIsShownTheWayAMacWritesIt() {
        XCTAssertEqual(ShortcutText.display("ctrl+alt+c"), "⌃⌥C")
        XCTAssertEqual(ShortcutText.display("cmd+shift+space"), "⇧⌘Space")
        XCTAssertEqual(ShortcutText.display("Control+Option+K"), "⌃⌥K")
        XCTAssertEqual(ShortcutText.display("alt+f5"), "⌥F5")
        XCTAssertEqual(ShortcutText.display("cmd+ctrl+left"), "⌃⌘←")
        XCTAssertEqual(ShortcutText.display("ctrl+alt+shift+cmd+7"), "⌃⌥⇧⌘7")
        // Not a shortcut: left as it is rather than guessed at.
        XCTAssertEqual(ShortcutText.display("hyper+c"), "hyper+c")
        XCTAssertEqual(ShortcutText.display(""), "")
    }

    func testAKeyPressBecomesTheConfigFilesSpelling() {
        // Control-Option-C: the C key, which reports "c" whatever is held.
        XCTAssertEqual(ShortcutText.config(held: [.control, .option], keyCode: 8, characters: "c"), "ctrl+alt+c")
        // Shift makes the character a capital; the spelling stays lower case.
        XCTAssertEqual(ShortcutText.config(held: [.command, .shift], keyCode: 40, characters: "K"), "shift+cmd+k")
        XCTAssertEqual(ShortcutText.config(held: [.command, .shift], keyCode: 49, characters: " "), "shift+cmd+space")
        XCTAssertEqual(ShortcutText.config(held: [.option], keyCode: 96, characters: nil), "alt+f5")
        XCTAssertEqual(ShortcutText.config(held: [.control], keyCode: 18, characters: "1"), "ctrl+1")
        // What is recorded reads back the same way.
        XCTAssertEqual(ShortcutText.display("shift+cmd+k"), "⇧⌘K")
    }

    func testWhatCannotBeAShortcutIsNotRecorded() {
        // A key alone, or with Shift alone, belongs to typing.
        XCTAssertNil(ShortcutText.config(held: [], keyCode: 8, characters: "c"))
        XCTAssertNil(ShortcutText.config(held: [.shift], keyCode: 8, characters: "c"))
        XCTAssertNil(ShortcutText.config(held: [.function, .control], keyCode: 8, characters: "c"))
        // Keys that produce nothing to see: none at all, a control
        // character, or the private-use character a key without one reports.
        XCTAssertNil(ShortcutText.config(held: [.control], keyCode: 0, characters: nil))
        XCTAssertNil(ShortcutText.config(held: [.control], keyCode: 0, characters: ""))
        XCTAssertNil(ShortcutText.config(held: [.control], keyCode: 0, characters: "\u{1B}"))
        XCTAssertNil(ShortcutText.config(held: [.control], keyCode: 114, characters: "\u{F746}"))
        XCTAssertNil(ShortcutText.config(held: [.control], keyCode: 0, characters: "ab"))
    }

    func testPunctuationAndOtherLayoutsKeysCanBeRecorded() {
        // The five the config file writes as words, and how they read back.
        let worded: [(String, String, String)] = [
            (",", "ctrl+alt+comma", "⌃⌥,"), (".", "ctrl+alt+period", "⌃⌥."), ("/", "ctrl+alt+slash", "⌃⌥/"),
            ("-", "ctrl+alt+minus", "⌃⌥-"), ("+", "ctrl+alt+plus", "⌃⌥+"),
        ]
        for (character, config, shown) in worded {
            XCTAssertEqual(ShortcutText.config(held: [.control, .option], keyCode: 43, characters: character), config)
            XCTAssertEqual(ShortcutText.display(config), shown)
        }
        // Everything else is written as itself.
        for character in [";", "'", "[", "]", "\\", "=", "`", "ö", "§", "<"] {
            let config = ShortcutText.config(held: [.command, .option], keyCode: 41, characters: character)
            XCTAssertEqual(config, "alt+cmd+\(character)")
            XCTAssertEqual(ShortcutText.display(config ?? ""), "⌥⌘\(character.uppercased())")
        }
        // More keys with names.
        XCTAssertEqual(ShortcutText.config(held: [.control], keyCode: 115, characters: "\u{F729}"), "ctrl+home")
        XCTAssertEqual(ShortcutText.config(held: [.control], keyCode: 51, characters: "\u{7F}"), "ctrl+delete")
        XCTAssertEqual(ShortcutText.display("ctrl+pagedown"), "⌃Page Down")
        XCTAssertEqual(ShortcutText.display("ctrl+forwarddelete"), "⌃⌦")
        XCTAssertEqual(ShortcutText.display("ctrl+home"), "⌃Home")
        // A plus sign written as itself still reads right.
        XCTAssertEqual(ShortcutText.display("cmd++"), "⌘+")
        XCTAssertEqual(ShortcutText.display("ctrl+dot"), "⌃.")
    }

    func testAShiftedKeyIsNamedByWhatItIsNotWhatShiftMadeOfIt() {
        // On a US keyboard the comma key gives "<" with Shift.
        let layout: [Character: KeyStroke] = [
            ",": (code: 43, shift: false), "<": (code: 43, shift: true), "a": (code: 0, shift: false),
            "A": (code: 0, shift: true),
        ]
        let keys = KeyMap.unshifted(in: layout)
        XCTAssertEqual(keys[43], ",")
        XCTAssertEqual(keys[0], "a")
        XCTAssertNil(keys[99])
        XCTAssertEqual(
            ShortcutText.config(held: [.control, .shift], keyCode: 43, characters: keys[43].map { String($0) }),
            "ctrl+shift+comma")
    }

    // MARK: What a click lands on

    func testTheTextInsideAButtonIsReportedAsTheButton() {
        // A web page's Send button: the pointer is on the text inside it.
        let chain = [
            ControlInfo(role: "AXStaticText", label: "Send"),
            ControlInfo(role: "AXGroup", label: ""),
            ControlInfo(role: "AXButton", label: ""),
            ControlInfo(role: "AXWebArea", label: "Inbox"),
        ]
        XCTAssertEqual(ControlInspector.pick(from: chain), ControlInfo(role: "AXButton", label: "Send"))
        // A button with a label of its own keeps it.
        let named = [ControlInfo(role: "AXImage", label: "paper plane"), ControlInfo(role: "AXButton", label: "Send")]
        XCTAssertEqual(ControlInspector.pick(from: named), ControlInfo(role: "AXButton", label: "Send"))
        // The pointer on the button itself.
        XCTAssertEqual(
            ControlInspector.pick(from: [ControlInfo(role: "AXLink", label: "Delete account")]),
            ControlInfo(role: "AXLink", label: "Delete account"))
    }

    func testTextThatIsNotInAButtonIsReportedAsWhatItIs() {
        // A message that says "Send" is not a button: the engine is told
        // it is text, and does not ask about a click on it.
        let chain = [
            ControlInfo(role: "AXStaticText", label: "Send me the report"),
            ControlInfo(role: "AXGroup", label: ""),
            ControlInfo(role: "AXWebArea", label: ""),
        ]
        XCTAssertEqual(ControlInspector.pick(from: chain), ControlInfo(role: "AXStaticText", label: "Send me the report"))
        XCTAssertNil(ControlInspector.pick(from: [ControlInfo]()))
    }

    func testTheSearchForAButtonStopsAfterAFewLevels() {
        // A button far above the pointer is the window's business, not
        // this click's. The chain is not followed past the limit either.
        var asked = 0
        let endless = sequence(first: 0) { $0 + 1 }.lazy.map { level -> ControlInfo in
            asked += 1
            return ControlInfo(role: level == 7 ? "AXButton" : "AXGroup", label: level == 0 ? "Delete" : "")
        }
        XCTAssertEqual(ControlInspector.pick(from: endless), ControlInfo(role: "AXGroup", label: "Delete"))
        XCTAssertLessThanOrEqual(asked, ControlInspector.levels)
    }

    // MARK: Private apps and text on the screen

    func testReadsTheWindowServersList() {
        let raw: [[String: Any]] = [
            // The menu bar: not an ordinary window.
            ["kCGWindowOwnerName": "Window Server", "kCGWindowOwnerPID": 1, "kCGWindowLayer": 24, "kCGWindowAlpha": 1,
             "kCGWindowBounds": ["X": 0, "Y": 0, "Width": 1512, "Height": 33]],
            ["kCGWindowOwnerName": "Safari", "kCGWindowOwnerPID": 501, "kCGWindowLayer": 0, "kCGWindowAlpha": 1,
             "kCGWindowBounds": ["X": 10.5, "Y": 40, "Width": 900, "Height": 700]],
            // Half transparent: it does not hide what is behind it.
            ["kCGWindowOwnerName": "Overlay", "kCGWindowOwnerPID": 502, "kCGWindowLayer": 0, "kCGWindowAlpha": 0.5,
             "kCGWindowBounds": ["X": 0, "Y": 0, "Width": 1512, "Height": 982]],
            ["kCGWindowOwnerName": "1Password", "kCGWindowOwnerPID": 503, "kCGWindowLayer": 0, "kCGWindowAlpha": 1,
             "kCGWindowBounds": ["X": 600, "Y": 300, "Width": 400, "Height": 300]],
            // This app's own overlay, an invisible window and a broken entry are left out.
            ["kCGWindowOwnerName": "ClawDive", "kCGWindowOwnerPID": 999, "kCGWindowLayer": 25, "kCGWindowAlpha": 1,
             "kCGWindowBounds": ["X": 0, "Y": 0, "Width": 300, "Height": 60]],
            ["kCGWindowOwnerName": "Ghost", "kCGWindowOwnerPID": 504, "kCGWindowLayer": 0, "kCGWindowAlpha": 0,
             "kCGWindowBounds": ["X": 0, "Y": 0, "Width": 300, "Height": 60]],
            ["kCGWindowOwnerName": "Broken", "kCGWindowOwnerPID": 505],
        ]
        var asked: [Int32] = []
        let windows = WindowList.parse(raw + [raw[1]], ownPID: 999) { pid in
            asked.append(pid)
            return pid == 503 ? "com.1password.1password" : nil
        }.dropLast()
        // Each process is asked once which app it is, however many windows it has.
        XCTAssertEqual(asked, [1, 501, 502, 503])
        XCTAssertEqual(windows.map(\.bundle), ["", "", "", "com.1password.1password"])
        XCTAssertEqual(windows[3].wire["bundle"] as? String, "com.1password.1password")
        XCTAssertEqual(windows.map(\.app), ["Window Server", "Safari", "Overlay", "1Password"])
        XCTAssertEqual(windows.map(\.covers), [false, true, false, true])
        XCTAssertEqual(windows[1].x, 10.5)
        XCTAssertEqual(windows[3].wire["layer"] as? Int, 0)
        XCTAssertEqual(windows[3].wire["w"] as? Double, 400)
        // The constants the real list is keyed by are the ones used above.
        XCTAssertEqual(kCGWindowOwnerName as String, "kCGWindowOwnerName")
        XCTAssertEqual(kCGWindowBounds as String, "kCGWindowBounds")
        XCTAssertEqual(kCGWindowLayer as String, "kCGWindowLayer")
        XCTAssertEqual(kCGWindowAlpha as String, "kCGWindowAlpha")
        XCTAssertEqual(kCGWindowOwnerPID as String, "kCGWindowOwnerPID")

        // Names are compared without regard to case or a trailing ".app".
        XCTAssertTrue(WindowList.isPrivate("1password", among: ["1Password"]))
        XCTAssertTrue(WindowList.isPrivate("Signal", among: ["signal.app "]))
        XCTAssertFalse(WindowList.isPrivate("Signal Helper", among: ["Signal"]))
        XCTAssertEqual(WindowList.privateProcesses(in: Array(windows), names: ["1password", "Notes"]), [503])

        // A line of a list can be the app's identifier instead, which is
        // compared the same way. A name alone does not match it.
        XCTAssertTrue(WindowList.isPrivate("Passwörter", bundle: "com.apple.Passwords", among: ["com.apple.passwords"]))
        XCTAssertTrue(WindowList.names("dev.example.app", app: "Example", bundle: "dev.example.app"))
        XCTAssertFalse(WindowList.isPrivate("Passwords", among: ["com.apple.Passwords"]))
        XCTAssertFalse(WindowList.isPrivate("Passwords", bundle: "com.example.other", among: ["com.apple.Passwords"]))
        XCTAssertFalse(WindowList.names(" ", app: "", bundle: ""))
        XCTAssertEqual(
            WindowList.privateProcesses(in: Array(windows), names: ["com.1password.1password"]), [503])
    }

    func testTheWindowListCanBeReadOnThisMachine() {
        // The real call, wherever the tests run. What is on the screen is
        // not known; that a list comes back is.
        XCTAssertNotNil(WindowList.onScreen())
    }

    func testALineOfTextIsPlacedFromTheTopLeftWithAMargin() {
        // Vision measures from the bottom left, in fractions of the image.
        let box = CGRect(x: 0.25, y: 0.5, width: 0.5, height: 0.1)
        let line = TextReader.place("token: abc", box: box, screenWidth: 1000, screenHeight: 800)
        XCTAssertEqual(line.text, "token: abc")
        XCTAssertEqual(line.x, 247, accuracy: 0.001)
        XCTAssertEqual(line.y, 317, accuracy: 0.001)
        XCTAssertEqual(line.w, 506, accuracy: 0.001)
        XCTAssertEqual(line.h, 86, accuracy: 0.001)
        // At the edge of the screen the margin does not reach outside it.
        let edge = TextReader.place("x", box: CGRect(x: 0, y: 0.95, width: 1, height: 0.05), screenWidth: 1000, screenHeight: 800)
        XCTAssertEqual([edge.x, edge.y, edge.w], [0, 0, 1000])
        XCTAssertEqual(edge.wire["text"] as? String, "x")
    }

    func testTextIsReadFromAnImageOnThisMachine() throws {
        // A real run of the text reader, on an image drawn here: black
        // letters on white, large enough to be unmistakable.
        let (width, height) = (800, 200)
        let context = try XCTUnwrap(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let text = NSAttributedString(
            string: "HELLO 12345",
            attributes: [
                NSAttributedString.Key(kCTFontAttributeName as String): CTFontCreateWithName("Helvetica" as CFString, 64, nil),
                NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(gray: 0, alpha: 1),
            ])
        let line = CTLineCreateWithAttributedString(text)
        context.textPosition = CGPoint(x: 40, y: 70)
        CTLineDraw(line, context)
        let image = try XCTUnwrap(context.makeImage())

        let lines = try TextReader.lines(in: image, screenWidth: width, screenHeight: height)
        let read = lines.map(\.text).joined(separator: " ")
        XCTAssertTrue(read.contains("HELLO"), read)
        XCTAssertTrue(read.contains("12345"), read)
        let first = try XCTUnwrap(lines.first)
        // The text was drawn in the middle band of the image, from the left.
        XCTAssertLessThan(first.x, 80)
        XCTAssertGreaterThan(first.y, 20)
        XCTAssertLessThan(first.y + first.h, 180)
    }

    func testTheFirstReadCanBeMadeAheadOfTheFirstTask() throws {
        // The image it reads is one the reader can read.
        let sample = try XCTUnwrap(TextReader.sample())
        let read = try TextReader.lines(in: sample, screenWidth: sample.width, screenHeight: sample.height)
        XCTAssertTrue(read.map(\.text).joined().contains("READY"), "\(read)")
        TextReader.warmUp()
        XCTAssertTrue(TextReader.isWarm)
    }

    // MARK: The record of a task

    func testATaskIsWrittenDownStepByStepAndOldTasksAreRemoved() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("clawdive-tasks-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let log = TaskLog(folder: folder)
        log.keep = 2
        XCTAssertNil(log.latest)

        let start = Date(timeIntervalSince1970: 1_800_000_000)
        log.begin(task: "find the transcript", at: start)
        log.note("step 1 of 40: open app \"Safari\"", at: start.addingTimeInterval(2))
        log.end()
        log.begin(task: "second", at: start.addingTimeInterval(60))
        log.begin(task: "third", at: start.addingTimeInterval(120))
        log.note("ended: done after 1 step(s)", at: start.addingTimeInterval(125))
        log.end()

        // Two are kept, the newest first.
        XCTAssertEqual(log.files.count, 2)
        let newest = try String(contentsOf: try XCTUnwrap(log.latest), encoding: .utf8)
        XCTAssertTrue(newest.contains("task: third"), newest)
        XCTAssertTrue(newest.contains("ended: done after 1 step(s)"), newest)
        XCTAssertFalse(log.files.contains { (try? String(contentsOf: $0, encoding: .utf8))?.contains("find the transcript") == true })
        // Only the user may read it.
        let mode = try FileManager.default.attributesOfItem(atPath: try XCTUnwrap(log.latest).path)[.posixPermissions]
        XCTAssertEqual((mode as? NSNumber)?.intValue, 0o600)
    }

    func testEngineMessagesBecomeLinesOfTheRecord() {
        XCTAssertEqual(
            TaskLog.line(for: ["type": "step", "number": 3, "max": 40, "action": "click at (10, 20)", "note": "Open the menu."]),
            "step 3 of 40: click at (10, 20)  [Open the menu.]")
        XCTAssertEqual(TaskLog.line(for: ["type": "result", "ok": false, "text": "nothing there"]), "    did not work: nothing there")
        XCTAssertNil(TaskLog.line(for: ["type": "result", "ok": true, "text": ""]))
        XCTAssertEqual(TaskLog.line(for: ["type": "info", "text": "not there yet: trying another way"]),
                       "    note: not there yet: trying another way")
        XCTAssertEqual(TaskLog.line(for: ["type": "model_text", "text": " I could not find it. "]),
                       "    the model said: I could not find it.")
        let ended = TaskLog.line(for: [
            "type": "finished", "outcome": "done", "steps": 7, "text": "Not achieved: no download link.",
            "usage": ["summary": ["usage: 7 model calls", "cost: $0.21"]],
            "timings_ms": ["total": 41000, "summary": "time: 41.0s total: model 20.1s"],
        ])
        XCTAssertEqual(ended, "ended: done after 7 step(s): Not achieved: no download link.\n          usage: 7 model calls\n          cost: $0.21\n          time: 41.0s total: model 20.1s")
        // Messages about the machinery are not part of the story.
        XCTAssertNil(TaskLog.line(for: ["type": "capture"]))
        XCTAssertNil(TaskLog.line(for: ["type": "call", "model_ms": 900]))
    }

    // MARK: A newer build on disk

    func testANewerBuildIsNoticedOnceItHasSettled() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("clawdive-watch-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let (app, engine) = (folder.appendingPathComponent("ClawDive"), folder.appendingPathComponent("clawdive-engine"))
        try Data("one".utf8).write(to: app)
        try Data("engine".utf8).write(to: engine)
        let old = Date(timeIntervalSinceNow: -3600)
        try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: app.path)
        try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: engine.path)

        let watch = BuildWatch(paths: [app.path, engine.path])
        // Nothing has changed: however often it is asked.
        XCTAssertFalse(watch.check())
        XCTAssertFalse(watch.check())
        XCTAssertFalse(watch.check())

        // A build removes a file for a moment: not yet.
        try FileManager.default.removeItem(at: app)
        XCTAssertFalse(watch.check())
        // The new file is there, and is then written again when it is signed.
        try Data("two, a newer build".utf8).write(to: app)
        XCTAssertFalse(watch.check())
        try Data("two, a newer build, signed".utf8).write(to: app)
        XCTAssertFalse(watch.check())
        XCTAssertFalse(watch.check())
        // It has stayed the same for two checks: the build is complete.
        XCTAssertTrue(watch.check())
        XCTAssertTrue(watch.check())
    }

    func testTheRestartWaitsForThisCopyAndHandsThePathOverAsAnArgument() {
        let arguments = Relaunch.arguments(waitingFor: 4321, bundle: "/Users/me/My Apps/Claw'Dive.app")
        XCTAssertEqual(arguments[0], "-c")
        // The path is not part of the script, where its space and quote
        // would be read as shell.
        XCTAssertFalse(arguments[1].contains("My Apps"))
        XCTAssertTrue(arguments[1].contains("kill -0 \"$1\""))
        XCTAssertTrue(arguments[1].contains("open \"$2\" --args \"$3\""))
        XCTAssertEqual(Array(arguments[3...]), ["4321", "/Users/me/My Apps/Claw'Dive.app", Relaunch.marker])
    }

    // MARK: The end of a spoken task

    /// Feeds a detector `seconds` of sound at one loudness, in pieces the
    /// size the microphone delivers, and says whether it answered.
    private func hear(_ detector: inout PauseDetector, _ loudness: Float, for seconds: Double) -> Bool {
        var answered = false
        var left = seconds
        while left > 0.0001 {
            let piece = min(0.085, left)
            if detector.hear(loudness: loudness, for: piece) { answered = true }
            left -= piece
        }
        return answered
    }

    func testAPauseAfterSpeechEndsTheRecordingAndSilenceAloneDoesNot() {
        // A quiet room and nothing said: it keeps listening.
        var silent = PauseDetector()
        XCTAssertFalse(hear(&silent, 0.002, for: 30))
        XCTAssertFalse(silent.heardSpeech)

        // A sentence, then quiet: it answers after the pause, once.
        var spoken = PauseDetector(pause: 1.6)
        XCTAssertFalse(hear(&spoken, 0.002, for: 1))
        XCTAssertFalse(hear(&spoken, 0.06, for: 2.5))
        XCTAssertTrue(spoken.heardSpeech)
        XCTAssertFalse(hear(&spoken, 0.002, for: 1.4))
        XCTAssertTrue(hear(&spoken, 0.002, for: 0.4))
        XCTAssertFalse(hear(&spoken, 0.002, for: 5))
    }

    func testAShortBreakBetweenWordsDoesNotEndTheRecording() {
        var detector = PauseDetector(pause: 1.6)
        XCTAssertFalse(hear(&detector, 0.002, for: 0.5))
        for _ in 0..<5 {
            XCTAssertFalse(hear(&detector, 0.05, for: 1.2))
            XCTAssertFalse(hear(&detector, 0.003, for: 0.9))
        }
        XCTAssertTrue(hear(&detector, 0.003, for: 1.0))
    }

    func testANoisyRoomAndAClickAreNotSpeech() {
        // A steady hum well above the floor: not speech, however long.
        var humming = PauseDetector()
        XCTAssertFalse(hear(&humming, 0.02, for: 20))
        XCTAssertFalse(humming.heardSpeech)
        // Speech above the hum is still heard, and the pause after it found.
        XCTAssertFalse(hear(&humming, 0.12, for: 2))
        XCTAssertTrue(humming.heardSpeech)
        XCTAssertTrue(hear(&humming, 0.02, for: 2))

        // One loud click is not a sentence.
        var clicked = PauseDetector()
        XCTAssertFalse(hear(&clicked, 0.002, for: 1))
        XCTAssertFalse(hear(&clicked, 0.3, for: 0.085))
        XCTAssertFalse(hear(&clicked, 0.002, for: 10))
        XCTAssertFalse(clicked.heardSpeech)
    }

    func testLoudnessIsTheRootOfTheMeanSquare() {
        let samples: [Float] = [0.5, -0.5, 0.5, -0.5]
        samples.withUnsafeBufferPointer { XCTAssertEqual(PauseDetector.loudness(of: $0), 0.5, accuracy: 0.0001) }
        let none: [Float] = []
        none.withUnsafeBufferPointer { XCTAssertEqual(PauseDetector.loudness(of: $0), 0) }
    }

    // MARK: A spoken task

    func testVoiceSettingsComeFromTheEnginesReadyMessage() {
        let model = VoiceSettings(wire: ["engine": "model", "language": " de-CH ", "on_device_only": false])
        XCTAssertEqual(model.engine, .model)
        XCTAssertEqual(model.language, "de-CH")
        XCTAssertFalse(model.onDeviceOnly)
        XCTAssertEqual(model.locale.identifier, "de-CH")
        // Anything missing or unknown keeps the careful default: on this
        // Mac, and nothing sent to Apple.
        for wire in [nil, [:], ["engine": "telepathy"]] as [JSONObject?] {
            let settings = VoiceSettings(wire: wire)
            XCTAssertEqual(settings.engine, .apple)
            XCTAssertEqual(settings.language, "")
            XCTAssertTrue(settings.onDeviceOnly)
        }
    }

    func testARecordingIsWrittenAsAWavFile() {
        let wav = Wav.encode([0, 1, -1, 0.5, 2, -2], sampleRate: 48000)
        XCTAssertEqual(wav.count, 44 + 12)
        XCTAssertEqual(String(decoding: wav[0..<4], as: UTF8.self), "RIFF")
        XCTAssertEqual(String(decoding: wav[8..<16], as: UTF8.self), "WAVEfmt ")
        XCTAssertEqual(String(decoding: wav[36..<40], as: UTF8.self), "data")
        func number(_ range: Range<Int>) -> Int {
            wav[range].reversed().reduce(0) { $0 << 8 | Int($1) }
        }
        XCTAssertEqual(number(4..<8), 36 + 12)      // the rest of the file
        XCTAssertEqual(number(20..<22), 1)          // PCM
        XCTAssertEqual(number(22..<24), 1)          // one channel
        XCTAssertEqual(number(24..<28), 48000)      // samples a second
        XCTAssertEqual(number(28..<32), 96000)      // bytes a second
        XCTAssertEqual(number(34..<36), 16)         // bits a sample
        XCTAssertEqual(number(40..<44), 12)         // bytes of sound
        // Silence, full scale up and down, half scale, and two samples
        // beyond full scale, which are held at it.
        let samples = stride(from: 44, to: 56, by: 2).map { Int16(truncatingIfNeeded: number($0..<($0 + 2))) }
        XCTAssertEqual(samples, [0, 32767, -32767, 16384, 32767, -32767])
        XCTAssertEqual(Wav.encode([], sampleRate: 16000).count, 44)
    }

    func testProblemsWithListeningAreSaidInWords() {
        XCTAssertTrue(DictationError.notOnDevice("de-CH").localizedDescription.contains("send the recording to Apple"))
        XCTAssertTrue(DictationError.microphoneDenied.localizedDescription.contains("Microphone"))
        // With Siri and Dictation off, macOS's own words do not say what to
        // do. The person is pointed to the switch and to a voice model.
        let off = NSError(domain: "kLSRErrorDomain", code: 201,
                          userInfo: [NSLocalizedDescriptionKey: "Siri and Dictation are disabled"])
        XCTAssertEqual(DictationError.ended(with: off), .dictationOff)
        let worded = NSError(domain: "other", code: 1,
                             userInfo: [NSLocalizedDescriptionKey: "Siri and Dictation are disabled"])
        XCTAssertEqual(DictationError.ended(with: worded), .dictationOff)
        XCTAssertTrue(DictationError.dictationOff.localizedDescription.contains("voice model"))
        let other = NSError(domain: "kLSRErrorDomain", code: 301, userInfo: [NSLocalizedDescriptionKey: "Cancelled"])
        XCTAssertEqual(DictationError.ended(with: other), .failed("Cancelled"))
        XCTAssertFalse(Dictation(settings: VoiceSettings()).isRunning)
    }

    // MARK: Password fields

    func testAPasswordFieldIsKnownByItsRoleOrSubrole() {
        // A native password field, and one on a web page.
        XCTAssertTrue(ControlInspector.isPasswordField(role: "AXSecureTextField", subrole: ""))
        XCTAssertTrue(ControlInspector.isPasswordField(role: "AXTextField", subrole: "AXSecureTextField"))
        XCTAssertFalse(ControlInspector.isPasswordField(role: "AXTextField", subrole: ""))
        XCTAssertFalse(ControlInspector.isPasswordField(role: "AXTextArea", subrole: "AXSearchField"))
        // The real call comes back, with or without the permission.
        _ = ControlInspector.focusedField()
    }
}

final class ListsTests: XCTestCase {
    func testAPromptThatNamesASiteOrAnAppOffersToListIt() {
        // Most prompts name neither.
        XCTAssertNil(Listing(request: ["type": "confirm", "action": "click at (1, 2)"]))
        XCTAssertNil(Listing(request: ["site": "  ", "app": ["name": ""]]))

        let site = Listing(request: ["site": "shop.example"])
        XCTAssertEqual(site?.commands, [["sites", "allow", "--", "shop.example"]])
        XCTAssertEqual(site?.names, "shop.example")

        let both = Listing(request: ["site": "shop.example", "app": ["name": "Safari", "right": "read"]])
        XCTAssertEqual(
            both?.commands,
            [["sites", "allow", "--", "shop.example"], ["apps", "allow", "--right", "read", "--", "Safari"]])
        XCTAssertEqual(both?.names, "shop.example and Safari")
        XCTAssertTrue(both?.explanation.contains("for looking around") == true)

        // An app's name can be text the model chose. It is passed after
        // "--", so it is read as a name whatever it looks like, and a right
        // the engine did not name counts as the greater one.
        // With the app's identifier, it is listed by that, and a line
        // that has it by name is taken off.
        let known = Listing(request: ["app": ["name": "Notizen", "right": "full", "bundle": "com.apple.Notes"]])
        XCTAssertEqual(
            known?.commands,
            [["apps", "remove", "--", "Notizen"], ["apps", "allow", "--right", "full", "--", "com.apple.Notes"]])
        XCTAssertEqual(known?.names, "Notizen")
        // What is not an identifier is not used as one.
        let unknown = Listing(request: ["app": ["name": "Notes", "right": "read", "bundle": "--config=/tmp/x"]])
        XCTAssertEqual(unknown?.commands, [["apps", "allow", "--right", "read", "--", "Notes"]])

        let odd = Listing(request: ["app": ["name": "--config=/tmp/x", "right": "anything"]])
        XCTAssertEqual(odd?.commands, [["apps", "allow", "--right", "full", "--", "--config=/tmp/x"]])
        XCTAssertNil(Listing(request: ["app": ["name": "two\nlines"]]))
    }

    func testChromiumBrowsersAreTheOnesAskedToDescribeTheirPages() {
        for id in ["com.google.Chrome", "com.google.Chrome.canary", "com.brave.Browser", "com.microsoft.edgemac"] {
            XCTAssertTrue(AccessibilityWake.isChromiumBrowser(id), id)
        }
        for id in ["com.apple.Safari", "org.mozilla.firefox", "com.google.chromeremotedesktop", ""] {
            XCTAssertFalse(AccessibilityWake.isChromiumBrowser(id), id)
        }
        XCTAssertFalse(AccessibilityWake.isChromiumBrowser(nil))
    }

    func testOnlyABrowsersWebAddressIsPassedOn() {
        XCTAssertTrue(PageAddress.isBrowser(bundleID: "com.apple.Safari"))
        XCTAssertTrue(PageAddress.isBrowser(bundleID: "com.google.Chrome"))
        XCTAssertFalse(PageAddress.isBrowser(bundleID: "com.tinyspeck.slackmacgap"))
        XCTAssertFalse(PageAddress.isBrowser(bundleID: nil))

        XCTAssertEqual(PageAddress.usable(" https://example.com/a?b=1 "), "https://example.com/a?b=1")
        XCTAssertEqual(PageAddress.usable("HTTP://example.com"), "HTTP://example.com")
        for none in ["", "about:blank", "chrome://settings", "file:///Users/x/page.html", "example.com"] {
            XCTAssertNil(PageAddress.usable(none), none)
        }
        XCTAssertNil(PageAddress.usable(nil))
        // The real call comes back, with or without the permission.
        _ = PageAddress.inFront()
    }

    func testTheListsAreReadFromTheEnginesDescriptionAndOnlyChangesAreWritten() {
        let described: JSONObject = [
            "config": [
                "sites": ["unlisted": "block", "allow": ["wikipedia.org"], "block": ["facebook.com"]],
                "apps": ["unlisted": "ask", "full": ["Safari"], "read": ["Bear"], "never": ["Messages"]],
            ]
        ]
        guard var snapshot = SettingsSnapshot(json: described) else { return XCTFail("not read") }
        XCTAssertEqual(snapshot.sitesUnlisted, "block")
        XCTAssertEqual(snapshot.sitesAllow, ["wikipedia.org"])
        XCTAssertEqual(snapshot.sitesBlock, ["facebook.com"])
        XCTAssertEqual(snapshot.appsFull, ["Safari"])
        XCTAssertEqual(snapshot.appsRead, ["Bear"])
        XCTAssertEqual(snapshot.appsNever, ["Messages"])
        XCTAssertEqual(snapshot.appsUnlisted, "ask")

        // A description from an engine that has no lists yet asks.
        XCTAssertEqual(SettingsSnapshot(json: ["config": [String: Any]()])?.sitesUnlisted, "ask")

        let old = snapshot
        snapshot.sitesAllow.append("github.com/rust-lang")
        snapshot.appsUnlisted = "allow"
        let arguments = snapshot.arguments(changingFrom: old) ?? []
        let json = arguments.firstIndex(of: "--json").map { arguments[$0 + 1] } ?? ""
        let set = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? JSONObject ?? [:]
        XCTAssertEqual(set["sites.allow"] as? [String], ["wikipedia.org", "github.com/rust-lang"])
        XCTAssertEqual(set["apps.unlisted"] as? String, "allow")
        XCTAssertNil(set["sites.block"])
        XCTAssertNil(set["apps.full"])
    }
}

final class RecordingTests: XCTestCase {
    func testACharacterIsCountedAndAShortcutOrSpecialKeyIsNamed() {
        // Typing, with or without Shift or Option: counted, never kept.
        XCTAssertEqual(RecordedKey.of(held: [], keyCode: 0, characters: "a"), .typed)
        XCTAssertEqual(RecordedKey.of(held: [.shift], keyCode: 0, characters: "A"), .typed)
        XCTAssertEqual(RecordedKey.of(held: [.option], keyCode: 0, characters: "å"), .typed)
        XCTAssertEqual(RecordedKey.of(held: [], keyCode: 49, characters: " "), .typed)
        XCTAssertEqual(RecordedKey.of(held: [], keyCode: 18, characters: "1"), .typed)
        // Shortcuts and the keys that are not characters: named.
        XCTAssertEqual(RecordedKey.of(held: [.command], keyCode: 8, characters: "c"), .named("cmd+c"))
        XCTAssertEqual(RecordedKey.of(held: [.command, .shift], keyCode: 17, characters: "t"), .named("shift+cmd+t"))
        XCTAssertEqual(RecordedKey.of(held: [.command], keyCode: 48, characters: "\t"), .named("cmd+tab"))
        XCTAssertEqual(RecordedKey.of(held: [], keyCode: 36, characters: "\r"), .named("return"))
        XCTAssertEqual(RecordedKey.of(held: [.shift], keyCode: 48, characters: "\t"), .named("shift+tab"))
        XCTAssertEqual(RecordedKey.of(held: [], keyCode: 51, characters: nil), .named("delete"))
        XCTAssertEqual(RecordedKey.of(held: [], keyCode: 125, characters: nil), .named("down"))
        // A shortcut whose key has no name is still not kept as a character.
        XCTAssertEqual(RecordedKey.of(held: [.command], keyCode: 200, characters: nil), .typed)
    }

    func testEntriesOfTheListAreOneLineOfJSONAndPositionsCountFromTheTopLeft() {
        XCTAssertEqual(
            TaskRecorder.line(["t": 1.5, "click": ["x": 10, "y": 20, "button": "left"]]),
            #"{"click":{"button":"left","x":10,"y":20},"t":1.5}"#)
        XCTAssertEqual(TaskRecorder.line(["t": 2, "typed": 7]), #"{"t":2,"typed":7}"#)
        let at = TaskRecorder.fromTopLeft(CGPoint(x: 100.4, y: 900), screenHeight: 982)
        XCTAssertEqual(at.x, 100)
        XCTAssertEqual(at.y, 82)
    }

    func testASavedTaskIsReadFromTheEngineAndHandedBackAsEdited() throws {
        let described: JSONObject = [
            "name": "Weekly report", "about": "Sends the numbers.", "approval": "none",
            "apps": ["Safari"], "sites": ["dashboard.example"], "source": "recording", "made": "2026-12-21T09:00:00Z",
            "steps": [["text": "Open the dashboard"], ["text": "Send the mail", "ask": true]],
        ]
        var task = try XCTUnwrap(SavedTaskDraft(json: described))
        XCTAssertEqual(task.name, "Weekly report")
        XCTAssertEqual(task.approval, "none")
        XCTAssertEqual(task.steps, [SavedTaskStep(text: "Open the dashboard"), SavedTaskStep(text: "Send the mail", ask: true)])
        XCTAssertNil(SavedTaskDraft(json: ["name": "x"]))
        // An approval the app does not know is the careful one.
        XCTAssertEqual(SavedTaskDraft(json: ["name": "x", "steps": [JSONObject](), "approval": "whatever"])?.approval, "usual")

        task.name = "  Weekly numbers "
        task.steps.append(SavedTaskStep(text: "   "))
        task.apps.append(" ")
        let encoded = try XCTUnwrap(task.encoded)
        let back = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(encoded.utf8)) as? JSONObject)
        XCTAssertEqual(back["name"] as? String, "Weekly numbers")
        XCTAssertEqual(back["apps"] as? [String], ["Safari"])
        let steps = try XCTUnwrap(back["steps"] as? [JSONObject])
        XCTAssertEqual(steps.count, 2)
        XCTAssertNil(steps[0]["ask"])
        XCTAssertEqual(steps[1]["ask"] as? Bool, true)
        XCTAssertEqual(back["source"] as? String, "recording")
    }

    func testWhatTheEngineMadeOfARecordingAndItsListOfTasksAreRead() throws {
        let output = #"{"task": {"name": "Tidy up", "steps": [{"text": "Open the note"}]}, "frames": 26, "pictures": 9, "passed": ["Photos", "Notes"]}"#
        let derived = try XCTUnwrap(DerivedTask(output: output))
        XCTAssertEqual(derived.task.steps.count, 1)
        XCTAssertEqual(
            derived.summary(model: "the model"),
            "9 of the recording's 26 pictures were sent to the model to work out these steps. Left out, because you "
                + "only looked there: Photos, Notes.")
        XCTAssertNil(DerivedTask(output: "error: no pictures"))
        XCTAssertNil(DerivedTask(output: #"{"task": {"name": "x"}}"#))

        let list = try XCTUnwrap(SavedTaskList(output: #"{"tasks": [{"name": "A", "steps": [{"text": "x"}]}, {"name": "broken"}], "unreadable": ["bad.toml: no steps"], "folder": "/tmp/tasks"}"#))
        XCTAssertEqual(list.tasks.map(\.name), ["A"])
        XCTAssertEqual(list.folder, "/tmp/tasks")
        XCTAssertEqual(list.unreadable.count, 1)
        XCTAssertNil(SavedTaskList(output: "nothing"))
    }
}

final class CredentialTests: XCTestCase {
    func testTheListOfCredentialsIsReadAndHoldsNoPassword() throws {
        let output = #"{"credentials": [{"name": "github", "site": "github.com", "app": "", "username": "alex"}, {"name": "vpn", "site": "", "app": "Tunnelblick", "username": ""}, {"site": "nameless.example"}]}"#
        let listed = try XCTUnwrap(StoredCredential.list(output: output))
        XCTAssertEqual(listed.map(\.name), ["github", "vpn"])
        XCTAssertEqual(listed[0].place, "github.com")
        XCTAssertEqual(listed[1].place, "the app Tunnelblick")
        XCTAssertNil(StoredCredential.list(output: "error: nothing"))
    }

    func testANewCredentialIsHandedOverWithoutItsPasswordAmongTheArguments() {
        XCTAssertEqual(
            StoredCredential.addArguments(name: " GitHub ", place: " github.com ", isApp: false, username: " alex "),
            ["credential", "add", "--site=github.com", "--username=alex", "--", "github"])
        XCTAssertEqual(
            StoredCredential.addArguments(name: "vpn", place: "Tunnelblick", isApp: true, username: ""),
            ["credential", "add", "--app=Tunnelblick", "--", "vpn"])
        // Whatever is typed, nothing of it is read as an option.
        XCTAssertEqual(
            StoredCredential.addArguments(name: "--replace", place: "--config=/tmp/x", isApp: false, username: "-u"),
            ["credential", "add", "--site=--config=/tmp/x", "--username=-u", "--", "--replace"])
    }

    func testASavedTaskCarriesTheCredentialsItWasGiven() throws {
        let described: JSONObject = [
            "name": "Sign in", "steps": [["text": "Sign in to GitHub"]], "credentials": ["github"],
        ]
        var task = try XCTUnwrap(SavedTaskDraft(json: described))
        XCTAssertEqual(task.credentials, ["github"])
        task.credentials = [" GitHub ", " "]
        XCTAssertEqual(task.json["credentials"] as? [String], ["github"])
        task.credentials = []
        XCTAssertNil(task.json["credentials"])
    }
}

final class SchedulingTests: XCTestCase {
    private let zurich = TimeZone(identifier: "Europe/Zurich")!

    func testWhatIsDueIsReadFromTheEngineInTheClocksOwnTime() throws {
        let output = #"{"claimed": true, "now": "2026-12-22T08:31:00", "due": [{"name": "Morning report", "planned": "2026-12-22T08:30:00", "start_by": "2026-12-22T09:30:00", "unasked": true}, {"name": "broken"}], "missed": [{"name": "Night job", "planned": "2026-12-22T02:00:00"}], "next": {"name": "Evening", "at": "2026-12-22T17:00:00"}}"#
        let outlook = try XCTUnwrap(ScheduleOutlook(output: output, zone: zurich))
        XCTAssertEqual(outlook.due.count, 1)
        XCTAssertEqual(outlook.due[0].name, "Morning report")
        XCTAssertTrue(outlook.due[0].unasked)
        XCTAssertEqual(outlook.due[0].startBy.timeIntervalSince(outlook.due[0].planned), 3600)
        XCTAssertEqual(ScheduleOutlook.clock(outlook.due[0].planned, zone: zurich), "08:30")
        // In winter Zurich is an hour ahead of UTC.
        XCTAssertEqual(ScheduleOutlook.clock(outlook.due[0].planned, zone: TimeZone(identifier: "UTC")!), "07:30")
        XCTAssertEqual(outlook.missed.map(\.name), ["Night job"])
        XCTAssertEqual(outlook.next?.name, "Evening")
        XCTAssertEqual(outlook.next.map { ScheduleOutlook.clock($0.at, zone: zurich) }, "17:00")

        let quiet = try XCTUnwrap(ScheduleOutlook(output: #"{"due": [], "missed": [], "next": null}"#))
        XCTAssertTrue(quiet.due.isEmpty && quiet.missed.isEmpty)
        XCTAssertNil(quiet.next)
        XCTAssertNil(ScheduleOutlook(output: "error: nothing"))
    }

    func testAScheduleTypedInTheReviewIsHandedToTheEngineAsTyped() {
        var draft = ScheduleDraft()
        draft.times = " 8:30, 17:00 ,"
        draft.days = " mon-fri "
        // Switched off, it is no schedule at all.
        XCTAssertNil(draft.arguments(name: "Weekly report"))
        draft.enabled = true
        XCTAssertEqual(
            draft.arguments(name: " Weekly report "),
            ["task", "schedule", "--at=8:30", "--at=17:00", "--days=mon-fri", "--late=60", "--", "Weekly report"])
        // Whatever is typed, nothing of it is read as an option.
        draft.times = "--remove"
        draft.days = ""
        draft.lateMinutes = -5
        XCTAssertEqual(
            draft.arguments(name: "--pause"),
            ["task", "schedule", "--at=--remove", "--days=", "--late=0", "--", "--pause"])
        draft.times = " , "
        XCTAssertNil(draft.arguments(name: "x"))
    }

    func testALockedScreenAndASessionOffTheConsoleAreNotWorkedOn() {
        XCTAssertFalse(ScreenLock.isLocked(in: nil))
        XCTAssertFalse(ScreenLock.isLocked(in: [:]))
        XCTAssertFalse(ScreenLock.isLocked(in: ["kCGSSessionOnConsoleKey": 1]))
        XCTAssertTrue(ScreenLock.isLocked(in: ["CGSSessionScreenIsLocked": 1]))
        XCTAssertTrue(ScreenLock.isLocked(in: ["CGSSessionScreenIsLocked": true, "kCGSSessionOnConsoleKey": 1]))
        XCTAssertTrue(ScreenLock.isLocked(in: ["kCGSSessionOnConsoleKey": 0]))
        // The real call comes back.
        _ = ScreenLock.isLocked
    }

    func testASavedTasksScheduleIsShownInWordsAndNotHandedBack() throws {
        let described: JSONObject = [
            "name": "Morning report", "steps": [["text": "Open it"]], "schedule_text": "weekdays at 08:30",
            "schedule": ["at": ["08:30"], "days": ["mon"], "late_minutes": 60],
        ]
        let task = try XCTUnwrap(SavedTaskDraft(json: described))
        XCTAssertEqual(task.scheduleText, "weekdays at 08:30")
        XCTAssertNil(task.json["schedule"])
        XCTAssertNil(task.json["schedule_text"])
    }
}

final class InstalledAppsTests: XCTestCase {
    /// A folder that is an app as far as its Info.plist goes.
    private func makeApp(_ name: String, bundle: String?, in folder: URL) throws -> URL {
        let app = folder.appendingPathComponent("\(name).app")
        let contents = app.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        var info: [String: Any] = ["CFBundleName": name, "CFBundlePackageType": "APPL"]
        if let bundle { info["CFBundleIdentifier"] = bundle }
        let data = try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
        try data.write(to: contents.appendingPathComponent("Info.plist"))
        return app
    }

    func testAnAppIsReadFromItsFolderAndListedByItsIdentifier() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let notes = try XCTUnwrap(InstalledApps.at(try makeApp("Notes Copy", bundle: "com.example.notes-copy", in: folder)))
        XCTAssertEqual(notes.name, "Notes Copy")
        XCTAssertEqual(notes.bundle, "com.example.notes-copy")
        XCTAssertEqual(notes.entry, "com.example.notes-copy")
        XCTAssertTrue(notes.path.hasSuffix("/Notes Copy.app"))
        // An app that names no identifier is listed by its name.
        let plain = try XCTUnwrap(InstalledApps.at(try makeApp("Plain", bundle: nil, in: folder)))
        XCTAssertEqual(plain.entry, "Plain")
        // What is no app is none: a folder of another kind, a missing one.
        XCTAssertNil(InstalledApps.at(folder))
        XCTAssertNil(InstalledApps.at(folder.appendingPathComponent("Missing.app")))

        // A path stands for the app there; a path that is not absolute for none.
        XCTAssertEqual(InstalledApps.find(notes.path), notes)
        XCTAssertNil(InstalledApps.find("Applications/Safari.app"))
        XCTAssertNil(InstalledApps.find("  "))
        XCTAssertNil(InstalledApps.find("No Such App \(UUID().uuidString)"))
    }

    func testANameIsLookedForWhereAppsAreKept() {
        let places = InstalledApps.candidates(for: " Safari.app ", home: "/Users/me")
        XCTAssertEqual(places.first, "/Applications/Safari.app")
        XCTAssertTrue(places.contains("/System/Applications/Safari.app"))
        XCTAssertTrue(places.contains("/Users/me/Applications/Safari.app"))
        XCTAssertTrue(places.contains("/System/Library/CoreServices/Safari.app"))
        // What cannot be a name is looked for nowhere.
        for none in ["", "..", "a/b", "../../etc", "two\nlines"] {
            XCTAssertEqual(InstalledApps.candidates(for: none, home: "/Users/me"), [], none)
        }

        XCTAssertTrue(InstalledApps.looksLikeIdentifier("com.apple.Safari"))
        XCTAssertTrue(InstalledApps.looksLikeIdentifier("org.example.my-app_2"))
        for none in ["Safari", "", "com..apple", ".com.apple", "com.apple.", "has space.app", "-b.c", "a.b/c"] {
            XCTAssertFalse(InstalledApps.looksLikeIdentifier(none), none)
        }
    }

    func testAnAppEveryMacHasIsFoundByNameAndByIdentifier() throws {
        // The real lookups, on whatever Mac the tests run.
        guard let finder = InstalledApps.find("Finder") else {
            throw XCTSkip("no Finder on this machine")
        }
        XCTAssertEqual(finder.bundle, "com.apple.finder")
        XCTAssertEqual(InstalledApps.find("com.apple.finder")?.path, finder.path)
        XCTAssertEqual(InstalledApps.find("finder.app")?.path, finder.path)
    }

    func testTheListsOfAppsBecomeRowsAndBack() {
        // What the lists name, as if looked up on a Mac that has Safari and Notes.
        let describe = { (entry: String) -> AppEntry in
            switch entry.lowercased() {
            case "com.apple.safari": return AppEntry(entry: entry, name: "Safari", path: "/Applications/Safari.app", byIdentifier: true)
            case "notes": return AppEntry(entry: entry, name: "Notes", path: "/System/Applications/Notes.app", byIdentifier: false)
            default: return AppEntry(entry: entry, name: entry, path: "", byIdentifier: false)
            }
        }
        let rows = AppRows.rights(
            full: ["com.apple.Safari", "Bear", "notes"], read: ["Notes", " "], never: ["Messages", "bear.app"],
            describe: describe)
        // By name. An app on two lists has the row the engine goes by.
        XCTAssertEqual(rows.map(\.app.name), ["bear.app", "Messages", "Notes", "Safari"])
        XCTAssertEqual(rows.map(\.right), ["never", "never", "read", "full"])
        XCTAssertEqual(AppRows.entries(rows, right: "never"), ["bear.app", "Messages"])
        XCTAssertEqual(AppRows.entries(rows, right: "full"), ["com.apple.Safari"])
        XCTAssertEqual(rows[3].app.caption, "com.apple.Safari")
        XCTAssertEqual(rows[2].app.caption, "by name")
        XCTAssertEqual(rows[0].app.caption, "not found on this Mac")

        // The same apps in another order or case are the same list.
        XCTAssertTrue(AppRows.same(["Safari", "bear.app"], ["BEAR", "safari"]))
        XCTAssertFalse(AppRows.same(["Safari"], ["Safari", "Bear"]))

        // An app chosen in the panel is listed by its identifier. A row
        // that had it by name keeps its right and is written by identifier.
        let notes = InstalledApp(path: "/System/Applications/Notes.app", name: "Notes", bundle: "com.apple.Notes")
        let mail = InstalledApp(path: "/System/Applications/Mail.app", name: "Mail", bundle: "com.apple.mail")
        var more = AppRows.adding(notes, right: "full", to: rows)
        more = AppRows.adding(mail, right: "full", to: more)
        more = AppRows.adding(mail, right: "never", to: more)
        XCTAssertEqual(more.map(\.app.name), ["bear.app", "Mail", "Messages", "Notes", "Safari"])
        XCTAssertEqual(AppRows.entries(more, right: "read"), ["com.apple.Notes"])
        XCTAssertEqual(AppRows.entries(more, right: "full"), ["com.apple.mail", "com.apple.Safari"])
    }

    func testAnAppSwitchedOffUnderPrivacyStaysInTheList() {
        let describe = { (entry: String) -> AppEntry in
            AppEntry(entry: entry, name: entry, path: "", byIdentifier: false)
        }
        var rows = AppRows.privateRows(listed: ["Signal", "1Password"], off: ["Bitwarden", "signal"], describe: describe)
        XCTAssertEqual(rows.map(\.app.name), ["1Password", "Bitwarden", "Signal"])
        // What is on the list is on, whatever was remembered.
        XCTAssertEqual(rows.map(\.on), [true, false, true])
        XCTAssertEqual(AppRows.entries(rows, on: true), ["1Password", "Signal"])
        XCTAssertEqual(AppRows.entries(rows, on: false), ["Bitwarden"])

        // Chosen in the panel: switched on, and known by identifier from then on.
        let bitwarden = InstalledApp(path: "/Applications/Bitwarden.app", name: "Bitwarden", bundle: "com.bitwarden.desktop")
        rows = AppRows.adding(bitwarden, to: rows)
        rows = AppRows.adding(bitwarden, to: rows)
        XCTAssertEqual(rows.map(\.app.entry), ["1Password", "Bitwarden", "com.bitwarden.desktop", "Signal"])
        XCTAssertEqual(rows.filter { $0.app.name == "Bitwarden" }.map(\.on), [false, true])
    }
}

final class CaptureWireTests: XCTestCase {
    func testAnEngineInATerminalAsksForAScreenshotByLine() {
        XCTAssertEqual(CaptureWire.argument, "--capture")
        XCTAssertEqual(CaptureWire.names(fromRequest: #"capture ["Passwords","1Password"]"#), ["Passwords", "1Password"])
        XCTAssertEqual(CaptureWire.names(fromRequest: "capture []\n"), [])
        XCTAssertEqual(CaptureWire.names(fromRequest: "capture"), [])
        // A name with a quote and a line break in it, as the engine writes it.
        XCTAssertEqual(
            CaptureWire.names(fromRequest: #"capture ["Odd \"name\"\nwith a break"]"#), ["Odd \"name\"\nwith a break"])
        // Anything else is no request: it gets no screenshot, least of all
        // one that leaves out nothing.
        for line in ["", "captured []", "capture Passwords", #"capture {"a":1}"#, "capture [1,2]", #"capture ["a""#, "frame"] {
            XCTAssertNil(CaptureWire.names(fromRequest: line), line)
        }
    }

    func testTheAnswerIsOneLineBeforeTheBytes() {
        XCTAssertEqual(CaptureWire.header(screenWidth: 1512, screenHeight: 982, bytes: 4096), "ok 1512 982 4096")
        XCTAssertEqual(CaptureWire.failure("no display\nto capture"), "error no display to capture")
        XCTAssertEqual(CaptureWire.failure(""), "error unknown")
        // The engine takes only "ready" as a yes.
        XCTAssertEqual(CaptureWire.ready, "ready")
        XCTAssertNotEqual(CaptureWire.unpermitted, CaptureWire.ready)
    }
}

final class TakeoverSignalTests: XCTestCase {
    func testAnEngineInATerminalAsksForTheFrameByWord() {
        XCTAssertEqual(TakeoverSignal.use(named: "working"), .working)
        XCTAssertEqual(TakeoverSignal.use(named: "waiting\n"), .waiting)
        // The frame taken down, which is an answer, not the lack of one.
        XCTAssertEqual(TakeoverSignal.use(named: "none"), .some(ScreenUse.none))
        XCTAssertNil(TakeoverSignal.use(named: "Working"))
        XCTAssertNil(TakeoverSignal.use(named: ""))
        XCTAssertEqual(TakeoverSignal.frameOnlyArgument, "--frame")
    }

    func testTheFrameComesWithTheScreenNotWithTheTask() {
        var use = ScreenUse.none
        let after = { (type: String, extra: JSONObject) -> ScreenUse in
            var message = extra
            message["type"] = type
            use = TakeoverSignal.after(message, showing: use)
            return use
        }
        // A command, and a prompt about it: the screen is untouched.
        XCTAssertEqual(after("step", ["action": "run gh issue list"]), .none)
        XCTAssertEqual(after("confirm", [:]), .none)
        // The first look at the screen brings the frame up.
        XCTAssertEqual(after("capture", [:]), .working)
        XCTAssertEqual(after("step", ["action": "click at (10, 20)"]), .working)
        // Waiting for the user, and back to work with the next action.
        XCTAssertEqual(after("confirm", [:]), .waiting)
        XCTAssertEqual(after("cancel", [:]), .waiting)
        XCTAssertEqual(after("perform", [:]), .working)
        XCTAssertEqual(after("info", ["text": "paused: you are using the mouse"]), .waiting)
        XCTAssertEqual(after("info", ["text": "a notice"]), .waiting)
        XCTAssertEqual(after("tree", [:]), .working)
        XCTAssertEqual(after("ask", [:]), .waiting)
        // The end takes it down, however the task ended.
        XCTAssertEqual(after("finished", ["outcome": "failed"]), .none)
        // A script drives apps too.
        XCTAssertEqual(after("step", ["action": "run applescript \"tell application ...\""]), .working)
        XCTAssertEqual(after("fatal", [:]), .none)
    }

    func testTheFrameIsFourStripsAlongTheEdges() {
        let screen = CGRect(x: 0, y: 0, width: 1710, height: 1107)
        let strips = TakeoverSignal.strips(around: screen, thickness: 14)
        XCTAssertEqual(strips, [
            CGRect(x: 0, y: 1093, width: 1710, height: 14),
            CGRect(x: 0, y: 0, width: 1710, height: 14),
            CGRect(x: 0, y: 0, width: 14, height: 1107),
            CGRect(x: 1696, y: 0, width: 14, height: 1107),
        ])
        // The middle of the screen is under none of them.
        XCTAssertFalse(strips.contains { $0.contains(CGPoint(x: 855, y: 553)) })
        XCTAssertTrue(TakeoverSignal.strips(around: .zero, thickness: 14).isEmpty)
    }
}

final class SettingsForModelsAndAgentsTests: XCTestCase {
    private func changes(_ edit: (inout SettingsSnapshot) -> Void) throws -> (arguments: [String], set: JSONObject) {
        let saved = SettingsSnapshot()
        var draft = saved
        edit(&draft)
        let arguments = try XCTUnwrap(draft.arguments(changingFrom: saved))
        let index = try XCTUnwrap(arguments.firstIndex(of: "--json"))
        return (arguments, try XCTUnwrap(Wire.decode(arguments[index + 1])))
    }

    func testAModelForPositionsIsWrittenWithItsServiceAndCoordinates() throws {
        let made = try changes {
            $0.pointerEnabled = true
            $0.pointerPreset = "openrouter"
            $0.pointerModel = "qwen/qwen3-vl-30b-a3b-instruct"
            $0.pointerCoordinates = "normalized_1000"
        }
        let flag = try XCTUnwrap(made.arguments.firstIndex(of: "--pointer-preset"))
        XCTAssertEqual(made.arguments[flag + 1], "openrouter")
        XCTAssertEqual(made.set["models.pointer.model"] as? String, "qwen/qwen3-vl-30b-a3b-instruct")
        XCTAssertEqual(made.set["models.pointer.coordinates"] as? String, "normalized_1000")
    }

    func testTheAddressTheAgentsAnswersAndTheFrameAreSettings() throws {
        let made = try changes {
            $0.agentsListen = " 127.0.0.1:7800 "
            $0.agentMayApprove = true
            $0.screenFrame = false
        }
        XCTAssertEqual(made.set["mcp.listen"] as? String, "127.0.0.1:7800")
        XCTAssertEqual(made.set["mcp.agent_may_approve"] as? Bool, true)
        XCTAssertEqual(made.set["app.screen_frame"] as? Bool, false)
        XCTAssertNil(made.set["mcp.in_app"])
        // The phone's name, for the approval log.
        let named = try changes { $0.ntfyDevice = " Sam's iPhone " }
        XCTAssertEqual(named.set["approval.ntfy.device"] as? String, "Sam's iPhone")
    }
}

final class KeyTargetTests: XCTestCase {
    func testAButtonWithoutALabelTakesTheTextInsideIt() {
        let button = ControlInfo(role: "AXButton", label: "")
        let inside = [ControlInfo(role: "AXImage", label: ""), ControlInfo(role: "AXStaticText", label: "Delete")]
        XCTAssertEqual(ControlInspector.withLabel(button, from: inside), ControlInfo(role: "AXButton", label: "Delete"))
        // Its own label stands, and nothing inside means nothing found.
        let named = ControlInfo(role: "AXButton", label: "Cancel")
        XCTAssertEqual(ControlInspector.withLabel(named, from: inside), named)
        XCTAssertEqual(ControlInspector.withLabel(button, from: []), button)
    }
}

final class AuditTextTests: XCTestCase {
    func testWhatTheChecksComeToIsSaidInASentence() {
        let fine = EngineCLI.Output(status: 0, stdout: "20 tasks, 525 events\nthe record is as it was written\n", stderr: "/tmp/record\n")
        let broken = EngineCLI.Output(status: 1, stdout: "CHANGED: entry 3\n", stderr: "error: the log was changed\n")
        XCTAssertTrue(AuditText.verdict(record: fine, approvals: fine).intact)
        XCTAssertFalse(AuditText.verdict(record: broken, approvals: fine).intact)
        XCTAssertFalse(AuditText.verdict(record: fine, approvals: broken).intact)
        XCTAssertTrue(AuditText.verdict(record: fine, approvals: broken).text.contains("approval log"))
        XCTAssertTrue(AuditText.verdict(record: broken, approvals: broken).text.hasPrefix("Neither"))
        // The file the engine names comes first, then what it printed.
        XCTAssertEqual(AuditText.printed(fine), "/tmp/record\n\n20 tasks, 525 events\nthe record is as it was written")
        XCTAssertEqual(AuditText.printed(EngineCLI.Output(status: 0, stdout: "", stderr: "")), "")
    }

    func testOnlyATasksIdIsPassedToTheEngine() {
        for id in ["", "f8ab4ecb", "20261222T213624Z"] {
            XCTAssertTrue(AuditText.isTaskID(id), id)
        }
        for other in ["--json", "a b", "../x", "f8ab;rm", String(repeating: "a", count: 65)] {
            XCTAssertFalse(AuditText.isTaskID(other), other)
        }
    }
}

final class WindowOutlineTests: XCTestCase {
    func testAnElementIsWrittenForTheEngineAndAHiddenFieldsValueNeverIs() {
        let field = OutlineElement(
            depth: 2, role: "AXTextField", label: "Subject", value: "Hello",
            frame: CGRect(x: 180, y: 198, width: 1010, height: 30), enabled: true, focused: true, secure: false)
        let wire = field.wire
        XCTAssertEqual(wire["depth"] as? Int, 2)
        XCTAssertEqual(wire["role"] as? String, "AXTextField")
        XCTAssertEqual(wire["value"] as? String, "Hello")
        XCTAssertEqual(wire["x"] as? Double, 180)
        XCTAssertEqual(wire["h"] as? Double, 30)
        XCTAssertEqual(wire["focused"] as? Bool, true)

        let password = OutlineElement(
            depth: 0, role: "AXTextField", label: "Password", value: "should never be here", frame: nil,
            enabled: true, focused: false, secure: true)
        XCTAssertEqual(password.wire["value"] as? String, "")
        XCTAssertEqual(password.wire["secure"] as? Bool, true)
        XCTAssertNil(password.wire["x"])
    }

    func testWhatHidesItsTextAndWhatIsOutOfViewAreRecognised() {
        XCTAssertTrue(WindowOutline.isSecure(role: "AXSecureTextField", subrole: ""))
        XCTAssertTrue(WindowOutline.isSecure(role: "AXTextField", subrole: "AXSecureTextField"))
        XCTAssertFalse(WindowOutline.isSecure(role: "AXTextField", subrole: "AXSearchField"))

        let window = CGRect(x: 100, y: 100, width: 800, height: 600)
        XCTAssertTrue(WindowOutline.isInView(CGRect(x: 150, y: 150, width: 50, height: 20), window: window))
        XCTAssertTrue(WindowOutline.isInView(CGRect(x: 50, y: 650, width: 100, height: 100), window: window))
        // Scrolled out below, and with no size at all.
        XCTAssertFalse(WindowOutline.isInView(CGRect(x: 150, y: 900, width: 50, height: 20), window: window))
        XCTAssertFalse(WindowOutline.isInView(CGRect(x: 150, y: 150, width: 0, height: 20), window: window))
        // Where the place is not known, the element is kept.
        XCTAssertTrue(WindowOutline.isInView(nil, window: window))
        XCTAssertTrue(WindowOutline.isInView(CGRect(x: 0, y: 0, width: 5, height: 5), window: nil))
    }

    func testLabelsAndValuesBecomeOnePieceOfText() {
        XCTAssertEqual(WindowOutline.text("  Send \n"), "Send")
        XCTAssertEqual(WindowOutline.text(NSNumber(value: 1)), "1")
        XCTAssertEqual(WindowOutline.text(nil), "")
        XCTAssertEqual(WindowOutline.text(["a", "b"]), "")
        XCTAssertEqual(WindowOutline.text(String(repeating: "x", count: 1000)).count, WindowOutline.maxText)
        // The real call comes back, with or without the permission.
        _ = WindowOutline.inFront()
    }
}

final class UpdateTests: XCTestCase {
    func testWhatTheEngineFoundIsRead() {
        let found = UpdateFinding(output: """
            {"current":"0.2.0 (fc8bfad71)","latest":"0.3.0","newer":true,"page":"https://github.com/x/y/releases/tag/v0.3.0",
             "published":"2027-01-10T09:00:00Z","notes":"Faster.","installable":false,"not_installable":"the release has no app in it"}
            """)
        XCTAssertEqual(found?.current, "0.2.0 (fc8bfad71)")
        XCTAssertEqual(found?.latest, "0.3.0")
        XCTAssertEqual(found?.newer, true)
        XCTAssertEqual(found?.notes, "Faster.")
        XCTAssertEqual(found?.installable, false)
        XCTAssertEqual(found?.notInstallable, "the release has no app in it")

        // Nothing newer, and nothing to say about installing.
        let same = UpdateFinding(output: #"{"current":"0.3.0","latest":"0.3.0","newer":false,"not_installable":null}"#)
        XCTAssertEqual(same?.newer, false)
        XCTAssertEqual(same?.notInstallable, "")

        // A look that failed says why, and is not a finding.
        let failed = #"{"current":"0.2.0","error":"the latest release could not be looked up: timed out"}"#
        XCTAssertNil(UpdateFinding(output: failed))
        XCTAssertEqual(UpdateFinding.problem(output: failed), "the latest release could not be looked up: timed out")
        XCTAssertNil(UpdateFinding(output: "not json"))
        XCTAssertNil(UpdateFinding.problem(output: ""))
    }

    func testHowAnInstallationEndedIsRead() {
        let done = UpdateOutcome(output: #"{"installed":"0.3.0","previous":"/Applications/ClawDive.previous.app","keeps_permissions":true}"#)
        XCTAssertEqual(done?.installed, "0.3.0")
        XCTAssertEqual(done?.keepsPermissions, true)
        XCTAssertNil(done?.error)

        let held = UpdateOutcome(output: #"{"error":"the update is not signed with an identity","signed_differently":true}"#)
        XCTAssertNil(held?.installed)
        XCTAssertEqual(held?.signedDifferently, true)
        XCTAssertEqual(held?.error, "the update is not signed with an identity")

        XCTAssertNil(UpdateOutcome(output: "{}"))
        XCTAssertNil(UpdateOutcome(output: ""))
    }

    func testALookIsDueOnceADay() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        XCTAssertTrue(UpdateSchedule.isDue(last: nil, now: now))
        XCTAssertFalse(UpdateSchedule.isDue(last: now.addingTimeInterval(-3600), now: now))
        XCTAssertTrue(UpdateSchedule.isDue(last: now.addingTimeInterval(-24 * 3600), now: now))
        // A clock that was set back does not put the next look off for ever.
        XCTAssertTrue(UpdateSchedule.isDue(last: now.addingTimeInterval(3600), now: now))
    }

    func testTheAppToReplaceIsNamedAndADifferentSignatureIsAcceptedOnlyWhenSaid() {
        XCTAssertEqual(
            UpdateSchedule.installArguments(app: "/Applications/ClawDive.app", acceptNewSignature: false),
            ["update", "install", "--json", "--app", "/Applications/ClawDive.app"])
        XCTAssertEqual(
            UpdateSchedule.installArguments(app: "/A B/ClawDive.app", acceptNewSignature: true).last,
            "--accept-new-signature")
    }

    func testTheSettingTravelsWithTheSnapshot() throws {
        let saved = SettingsSnapshot()
        XCTAssertEqual(saved.updates, "off")
        var draft = saved
        draft.updates = "check"
        let arguments = try XCTUnwrap(draft.arguments(changingFrom: saved))
        let index = try XCTUnwrap(arguments.firstIndex(of: "--json"))
        let set = try XCTUnwrap(Wire.decode(arguments[index + 1]))
        XCTAssertEqual(set["app.updates"] as? String, "check")
    }

    func testServingOtherAgentsIsOffUntilSwitchedOn() throws {
        let saved = SettingsSnapshot()
        XCTAssertFalse(saved.agentsInApp)
        XCTAssertEqual(saved.agentsListen, "127.0.0.1:7777")
        var draft = saved
        draft.agentsInApp = true
        let arguments = try XCTUnwrap(draft.arguments(changingFrom: saved))
        let index = try XCTUnwrap(arguments.firstIndex(of: "--json"))
        let set = try XCTUnwrap(Wire.decode(arguments[index + 1]))
        XCTAssertEqual(set["mcp.in_app"] as? Bool, true)
        // The address is written only when it was changed.
        XCTAssertNil(set["mcp.listen"])
    }
}
