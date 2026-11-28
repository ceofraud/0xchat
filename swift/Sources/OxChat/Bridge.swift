import Foundation
import COxChat

/// The Swift end of the C ABI: one engine, driven from the main thread only.
final class EngineBridge {
    private let handle: OpaquePointer
    private let decoder = JSONDecoder()
    /// Set once `shutdown(then:)` hands the engine to its own thread: every
    /// later call is a no-op, so nothing on the main thread races it.
    private var closed = false

    /// `wake` runs on arbitrary background threads.
    init(wake: @escaping () -> Void) {
        // Deliberately never released: IRC and DCC worker threads hold the
        // context pointer and can outlive `oxc_free` (shutdown only waits
        // on them up to a deadline), so freeing it would leave them a
        // dangling pointer. One engine per process, so this is one object.
        let box = Unmanaged.passRetained(WakeBox(wake))
        let cb: @convention(c) (UnsafeMutableRawPointer?) -> Void = { ctx in
            guard let ctx else { return }
            Unmanaged<WakeBox>.fromOpaque(ctx).takeUnretainedValue().fire()
        }
        handle = oxc_new(cb, box.toOpaque())!
    }

    private final class WakeBox {
        let fire: () -> Void
        init(_ f: @escaping () -> Void) { fire = f }
    }

    /// Raw JSON reply for `method`; `null` once shut down.
    func raw(_ method: String, _ args: [String: Any]? = nil) -> Data {
        guard !closed else { return Data("null".utf8) }
        return invoke(method, args)
    }

    private func invoke(_ method: String, _ args: [String: Any]?) -> Data {
        var argJSON: String?
        if let args, let d = try? JSONSerialization.data(withJSONObject: args) {
            argJSON = String(data: d, encoding: .utf8)
        }
        let reply: UnsafeMutablePointer<CChar>? = method.withCString { m in
            if let argJSON {
                return argJSON.withCString { oxc_call(handle, m, $0) }
            }
            return oxc_call(handle, m, nil)
        }
        guard let reply else { return Data("null".utf8) }
        defer { oxc_string_free(reply) }
        return Data(bytes: reply, count: strlen(reply))
    }

    /// Decoded reply; nil when the reply doesn't fit `T`.
    func call<T: Decodable>(_ method: String, _ args: [String: Any]? = nil, as: T.Type = T.self) -> T? {
        guard !closed else { return nil }
        let data = raw(method, args)
        do {
            return try decoder.decode(T.self, from: data)
        } catch {
            NSLog("0xchat: decoding \(method) failed: \(error)")
            return nil
        }
    }

    /// Fire-and-forget action.
    @discardableResult
    func send(_ method: String, _ args: [String: Any]? = nil) -> [String: Any]? {
        let data = raw(method, args)
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }

    /// Runs the engine's `shutdown` on a background thread (it waits on
    /// sockets and DCC workers, up to seconds), then `done` on the main
    /// thread. Call on the main thread; a second call does nothing.
    func shutdown(then done: @escaping () -> Void) {
        guard !closed else { return }
        closed = true
        DispatchQueue.global(qos: .userInitiated).async { [self] in
            _ = invoke("shutdown", nil)
            DispatchQueue.main.async(execute: done)
        }
    }

    deinit { oxc_free(handle) }
}
