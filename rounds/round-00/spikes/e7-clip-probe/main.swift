// E7 / E8 spike: background LaunchAgent app that polls the general pasteboard
// the way ws-daemon would (changeCount every 200 ms, read on change) and logs
// accessBehavior plus how long each read blocks. Never logs pasteboard content.
import AppKit
import Foundation

let logURL = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent("Library/Logs/ws-e7probe.jsonl")
let iso = ISO8601DateFormatter()
iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]

func log(_ fields: [String: Any]) {
    var f = fields
    f["t"] = iso.string(from: Date())
    f["pid"] = ProcessInfo.processInfo.processIdentifier
    guard let data = try? JSONSerialization.data(withJSONObject: f, options: [.sortedKeys]) else { return }
    if let h = try? FileHandle(forWritingTo: logURL) {
        h.seekToEndOfFile()
        h.write(data + Data("\n".utf8))
        try? h.close()
    } else {
        try? (data + Data("\n".utf8)).write(to: logURL)
    }
}

func behaviorName(_ pb: NSPasteboard) -> String {
    if #available(macOS 15.4, *) {
        switch pb.accessBehavior {
        case .default: return "default"
        case .ask: return "ask"
        case .alwaysAllow: return "alwaysAllow"
        case .alwaysDeny: return "alwaysDeny"
        @unknown default: return "unknown(\(pb.accessBehavior.rawValue))"
        }
    }
    return "unavailable"
}

let pb = NSPasteboard.general
let preview = UserDefaults.standard.bool(forKey: "EnablePasteboardPrivacyDeveloperPreview")
var lastCount = pb.changeCount
var lastBehavior = behaviorName(pb)
log(["event": "start", "bundle": Bundle.main.bundleIdentifier ?? "-", "change_count": lastCount,
     "access_behavior": lastBehavior, "privacy_preview_default": preview,
     "os": ProcessInfo.processInfo.operatingSystemVersionString])

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)

Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in
    let b = behaviorName(pb)
    if b != lastBehavior {
        log(["event": "access_behavior_changed", "from": lastBehavior, "to": b])
        lastBehavior = b
    }
    let c = pb.changeCount
    guard c != lastCount else { return }
    lastCount = c
    let types = (pb.types ?? []).map { $0.rawValue }
    let concealed = types.contains("org.nspasteboard.ConcealedType")
    let t0 = DispatchTime.now().uptimeNanoseconds
    let s = concealed ? nil : pb.string(forType: .string)
    let ms = Double(DispatchTime.now().uptimeNanoseconds - t0) / 1e6
    log(["event": "change", "change_count": c, "access_behavior": b, "type_count": types.count,
         "has_string_type": types.contains(NSPasteboard.PasteboardType.string.rawValue),
         "concealed": concealed, "read_ok": s != nil, "read_len": s?.utf16.count ?? -1,
         "read_ms": (ms * 10).rounded() / 10])
}
app.run()
