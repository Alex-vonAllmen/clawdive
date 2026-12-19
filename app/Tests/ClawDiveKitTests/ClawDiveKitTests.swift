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
