import Foundation

/// The Rust engine, running as a child process.
///
/// Messages from the engine are delivered through `onMessage` on the queue
/// given at creation. `send` may be called from any thread.
public final class EngineProcess {
    /// Called for every message the engine sends.
    public var onMessage: ((JSONObject) -> Void)?
    /// Called once when the engine exits, with its exit status.
    public var onExit: ((Int32) -> Void)?

    private let process = Process()
    private let input = Pipe()
    private let output = Pipe()
    private let callbackQueue: DispatchQueue
    private let writeLock = NSLock()
    private var buffer = LineBuffer()

    public init(executable: URL, arguments: [String], environment: [String: String]? = nil,
                callbackQueue: DispatchQueue = .main) {
        self.callbackQueue = callbackQueue
        process.executableURL = executable
        process.arguments = arguments
        if let environment {
            process.environment = environment
        }
        process.standardInput = input
        process.standardOutput = output
    }

    /// Starts the engine. Throws if the executable cannot be launched.
    public func start() throws {
        // The handler runs on one background queue at a time, so the buffer
        // needs no lock of its own.
        output.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard let self else { return }
            if data.isEmpty {
                handle.readabilityHandler = nil
                return
            }
            for line in self.buffer.append(data) {
                guard let message = Wire.decode(line) else { continue }
                self.callbackQueue.async { self.onMessage?(message) }
            }
        }
        process.terminationHandler = { [weak self] finished in
            guard let self else { return }
            self.callbackQueue.async { self.onExit?(finished.terminationStatus) }
        }
        try process.run()
    }

    /// Whether the engine process is alive.
    public var isRunning: Bool { process.isRunning }

    /// Sends one message to the engine.
    public func send(_ message: JSONObject) {
        guard let line = Wire.encode(message), let data = (line + "\n").data(using: .utf8) else { return }
        writeLock.lock()
        defer { writeLock.unlock() }
        try? input.fileHandleForWriting.write(contentsOf: data)
    }

    /// Answers a request from the engine. `fields` are the reply's own
    /// fields; the type and id are filled in.
    public func reply(to request: JSONObject, _ fields: JSONObject) {
        var message = fields
        message["type"] = "reply"
        message["id"] = request["id"]
        send(message)
    }

    /// Closes the connection, which makes the engine exit, and ends the
    /// process if it does not.
    public func terminate() {
        try? input.fileHandleForWriting.close()
        if process.isRunning {
            process.terminate()
        }
    }
}
