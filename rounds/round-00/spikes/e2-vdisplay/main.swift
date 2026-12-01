// WSVDisplay - E2 virtual display spike. Resident process owning one
// CGVirtualDisplay, JSONL evidence log, signal-driven probing.
import Foundation
import CoreGraphics
import AppKit
import ObjectiveC

// MARK: - args

struct Args {
    var widthPt = 1920
    var heightPt = 1080
    var hz: Double = 60
    var hidpi = 1
    var serial: UInt32 = 1
    var altWidthPt = 1440
    var altHeightPt = 900
}

func parseArgs() -> Args {
    var a = Args()
    var it = CommandLine.arguments.dropFirst().makeIterator()
    while let k = it.next() {
        guard let v = it.next() else { break }
        switch k {
        case "--width-pt": a.widthPt = Int(v) ?? a.widthPt
        case "--height-pt": a.heightPt = Int(v) ?? a.heightPt
        case "--hz": a.hz = Double(v) ?? a.hz
        case "--hidpi": a.hidpi = Int(v) ?? a.hidpi
        case "--serial": a.serial = UInt32(v) ?? a.serial
        case "--alt-width-pt": a.altWidthPt = Int(v) ?? a.altWidthPt
        case "--alt-height-pt": a.altHeightPt = Int(v) ?? a.altHeightPt
        default: break
        }
    }
    return a
}

let args = parseArgs()
let scale = args.hidpi != 0 ? 2 : 1
let primPxW = args.widthPt * scale
let primPxH = args.heightPt * scale
let altPxW = args.altWidthPt * scale
let altPxH = args.altHeightPt * scale

// MARK: - logging

let logDir = NSHomeDirectory() + "/Library/Logs/ws-e2"
try? FileManager.default.createDirectory(atPath: logDir, withIntermediateDirectories: true)
let logPath = logDir + "/vdisplay.jsonl"
if !FileManager.default.fileExists(atPath: logPath) {
    FileManager.default.createFile(atPath: logPath, contents: nil)
}
let logHandle = try! FileHandle(forWritingTo: URL(fileURLWithPath: logPath))
logHandle.seekToEndOfFile()
let logLock = NSLock()
let iso = ISO8601DateFormatter()
iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
iso.timeZone = TimeZone.current

func jlog(_ event: String, _ fields: [String: Any] = [:]) {
    var obj: [String: Any] = ["t": iso.string(from: Date()), "ev": event]
    for (k, v) in fields { obj[k] = v }
    logLock.lock()
    defer { logLock.unlock() }
    guard let data = try? JSONSerialization.data(withJSONObject: obj, options: []),
          let line = String(data: data, encoding: .utf8) else { return }
    logHandle.write((line + "\n").data(using: .utf8)!)
    try? logHandle.synchronize()
    FileHandle.standardOutput.write((line + "\n").data(using: .utf8)!)
}

// MARK: - runtime verification of the private API surface

func dumpMethods(_ cls: AnyClass?, _ name: String) {
    guard let cls = cls else {
        jlog("methoddump", ["class": name, "methods": ["<class missing>"]])
        return
    }
    var count: UInt32 = 0
    var out: [String] = []
    if let methods = class_copyMethodList(cls, &count) {
        for i in 0..<Int(count) {
            out.append(NSStringFromSelector(method_getName(methods[i])))
        }
        free(methods)
    }
    jlog("methoddump", ["class": name, "methods": out.sorted()])
}

// MARK: - snapshots (rule 8: never log kCGWindowName)

func displayUUID(_ id: CGDirectDisplayID) -> String {
    // extern declaration imports as Unmanaged; Create rule - caller owns.
    guard let cf = CGDisplayCreateUUIDFromDisplayID(id) else { return "" }
    return CFUUIDCreateString(nil, cf.takeRetainedValue()) as String
}

func displaySnapshot() -> [[String: Any]] {
    var count: UInt32 = 0
    CGGetOnlineDisplayList(0, nil, &count)
    var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
    CGGetOnlineDisplayList(count, &ids, &count)
    var out: [[String: Any]] = []
    for id in ids.prefix(Int(count)) {
        let b = CGDisplayBounds(id)
        let mode = CGDisplayCopyDisplayMode(id)
        let vendor = CGDisplayVendorNumber(id)
        let model = CGDisplayModelNumber(id)
        out.append([
            "id": Int(id),
            "isMain": CGDisplayIsMain(id) != 0,
            "isBuiltin": CGDisplayIsBuiltin(id) != 0,
            "isOnline": CGDisplayIsOnline(id) != 0,
            "isAsleep": CGDisplayIsAsleep(id) != 0,
            "bounds": ["x": Double(b.origin.x), "y": Double(b.origin.y), "w": Double(b.size.width), "h": Double(b.size.height)],
            "pixelsWide": CGDisplayPixelsWide(id),
            "pixelsHigh": CGDisplayPixelsHigh(id),
            "refresh": mode?.refreshRate ?? -1,
            "modeWidth": mode?.width ?? -1,
            "modeHeight": mode?.height ?? -1,
            "vendor": Int(vendor),
            "model": Int(model),
            "serial": Int(CGDisplaySerialNumber(id)),
            "uuid": displayUUID(id),
            "ours": vendor == 0x5753 && model == 0x0001,
        ])
    }
    return out
}

func logDisplaySnapshot(_ why: String) {
    jlog("snap.displays", ["why": why, "displays": displaySnapshot()])
}

func windowSnapshot() -> [[String: Any]] {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else {
        return []
    }
    var out: [[String: Any]] = []
    for w in list {
        guard let layer = w[kCGWindowLayer as String] as? Int, layer == 0 else { continue }
        let owner = w[kCGWindowOwnerName as String] as? String ?? ""
        let pid = w[kCGWindowOwnerPID as String] as? Int ?? 0
        var bx = 0.0, by = 0.0, bw = 0.0, bh = 0.0
        if let b = w[kCGWindowBounds as String] as? [String: Any] {
            bx = (b["X"] as? NSNumber)?.doubleValue ?? 0
            by = (b["Y"] as? NSNumber)?.doubleValue ?? 0
            bw = (b["Width"] as? NSNumber)?.doubleValue ?? 0
            bh = (b["Height"] as? NSNumber)?.doubleValue ?? 0
        }
        var did = CGDirectDisplayID(0)
        var dcount: UInt32 = 0
        let center = CGPoint(x: bx + bw / 2, y: by + bh / 2)
        CGGetDisplaysWithPoint(center, 1, &did, &dcount)
        out.append([
            "owner": owner,
            "pid": pid,
            "bounds": ["x": bx, "y": by, "w": bw, "h": bh],
            "display": Int(did),
        ])
    }
    return out
}

func logWindowSnapshot(_ why: String) {
    jlog("snap.windows", ["why": why, "windows": windowSnapshot()])
}

// MARK: - display creation

let VENDOR: UInt32 = 0x5753 // 'WS'
let PRODUCT: UInt32 = 0x0001

enum ModeSel { case primary, alt }
var currentSel = ModeSel.primary
var vdisplay: CGVirtualDisplay?

func buildModes(_ first: ModeSel) -> [CGVirtualDisplayMode] {
    let pm = CGVirtualDisplayMode(width: UInt(primPxW), height: UInt(primPxH), refreshRate: args.hz)!
    let am = CGVirtualDisplayMode(width: UInt(altPxW), height: UInt(altPxH), refreshRate: args.hz)!
    return first == .primary ? [pm, am] : [am, pm]
}

func makeSettings(_ sel: ModeSel) -> CGVirtualDisplaySettings {
    let s = CGVirtualDisplaySettings()
    s.hiDPI = UInt32(args.hidpi)
    s.modes = buildModes(sel)
    return s
}

func createDisplay() -> Bool {
    dumpMethods(NSClassFromString("CGVirtualDisplayDescriptor"), "CGVirtualDisplayDescriptor")
    dumpMethods(NSClassFromString("CGVirtualDisplayMode"), "CGVirtualDisplayMode")
    dumpMethods(NSClassFromString("CGVirtualDisplaySettings"), "CGVirtualDisplaySettings")
    dumpMethods(NSClassFromString("CGVirtualDisplay"), "CGVirtualDisplay")

    guard NSClassFromString("CGVirtualDisplay") != nil else {
        jlog("error", ["msg": "CGVirtualDisplay class missing on this macOS"])
        return false
    }
    let desc = CGVirtualDisplayDescriptor()
    desc.name = "Workstation Hub Virtual"
    desc.maxPixelsWide = UInt32(max(primPxW, altPxW))
    desc.maxPixelsHigh = UInt32(max(primPxH, altPxH))
    desc.sizeInMillimeters = CGSize(width: 597, height: 336)
    desc.serialNum = args.serial
    desc.productID = PRODUCT
    desc.vendorID = VENDOR
    desc.terminationHandler = { _, _ in
        jlog("terminated", ["msg": "system terminated the virtual display"])
    }
    let qSel = NSSelectorFromString("setDispatchQueue:")
    if desc.responds(to: qSel) {
        desc.perform(qSel, with: DispatchQueue.main)
    }

    guard let vd = CGVirtualDisplay(descriptor: desc) else {
        jlog("error", ["msg": "initWithDescriptor returned nil - private API unavailable?"])
        return false
    }
    vdisplay = vd
    jlog("created", ["displayID": Int(vd.displayID),
                     "primPx": "\(primPxW)x\(primPxH)", "altPx": "\(altPxW)x\(altPxH)",
                     "hidpi": args.hidpi, "targetPt": "\(args.widthPt)x\(args.heightPt)"])
    let ok = vd.apply(makeSettings(.primary))
    jlog("applied", ["displayID": Int(vd.displayID), "order": "primary-first", "ok": ok])
    return true
}

// MARK: - reconfiguration callback

func decodeFlags(_ f: CGDisplayChangeSummaryFlags) -> [String] {
    var out: [String] = []
    if f.contains(.beginConfigurationFlag) { out.append("begin") }
    if f.contains(.movedFlag) { out.append("moved") }
    if f.contains(.setMainFlag) { out.append("setMain") }
    if f.contains(.setModeFlag) { out.append("setMode") }
    if f.contains(.addFlag) { out.append("add") }
    if f.contains(.removeFlag) { out.append("remove") }
    if f.contains(.enabledFlag) { out.append("enabled") }
    if f.contains(.disabledFlag) { out.append("disabled") }
    if f.contains(.mirrorFlag) { out.append("mirror") }
    if f.contains(.unMirrorFlag) { out.append("unmirror") }
    if f.contains(.desktopShapeChangedFlag) { out.append("desktopShape") }
    return out
}

let reconfigCb: CGDisplayReconfigurationCallBack = { display, flags, _ in
    jlog("reconfig", ["displayID": Int(display), "flags": decodeFlags(flags), "raw": Int(flags.rawValue)])
    jlog("snap.displays", ["why": "reconfig", "displays": displaySnapshot()])
}

// MARK: - signals

signal(SIGUSR1, SIG_IGN)
signal(SIGUSR2, SIG_IGN)
signal(SIGTERM, SIG_IGN)

let srcUsr1 = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .main)
srcUsr1.setEventHandler {
    jlog("sigusr1", [:])
    logWindowSnapshot("sigusr1")
    logDisplaySnapshot("sigusr1")
}
srcUsr1.resume()

let srcUsr2 = DispatchSource.makeSignalSource(signal: SIGUSR2, queue: .main)
srcUsr2.setEventHandler {
    guard let vd = vdisplay else { return }
    let beforeID = Int(vd.displayID)
    let beforeMode = CGDisplayCopyDisplayMode(CGDirectDisplayID(beforeID))
    let target: ModeSel = currentSel == .primary ? .alt : .primary
    jlog("sigusr2.begin", ["displayID_before": beforeID,
                           "target": target == .primary ? "primary" : "alt",
                           "mode_before_w": beforeMode?.width ?? -1,
                           "mode_before_h": beforeMode?.height ?? -1])
    let s = CGVirtualDisplaySettings()
    s.hiDPI = UInt32(args.hidpi)
    let pxW = target == .primary ? primPxW : altPxW
    let pxH = target == .primary ? primPxH : altPxH
    s.modes = [CGVirtualDisplayMode(width: UInt(pxW), height: UInt(pxH), refreshRate: args.hz)!]
    let ok = vd.apply(s)
    let afterID = Int(vd.displayID)
    let afterMode = CGDisplayCopyDisplayMode(CGDirectDisplayID(afterID))
    let allModes = CGDisplayCopyAllDisplayModes(CGDirectDisplayID(afterID), [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary)
    jlog("sigusr2.applied", ["ok": ok, "displayID_after": afterID,
                             "mode_after_w": afterMode?.width ?? -1,
                             "mode_after_h": afterMode?.height ?? -1,
                             "copymode_nil": afterMode == nil,
                             "all_modes_count": allModes.map { CFArrayGetCount($0) } ?? -1])
    currentSel = target
    logDisplaySnapshot("sigusr2")
    logWindowSnapshot("sigusr2")
}
srcUsr2.resume()

let srcTerm = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
srcTerm.setEventHandler {
    jlog("sigterm", [:])
    vdisplay = nil
    NSApp.terminate(nil)
}
srcTerm.resume()

// MARK: - main

jlog("boot", ["pid": ProcessInfo.processInfo.processIdentifier,
              "args": ["wpt": args.widthPt, "hpt": args.heightPt, "hz": args.hz, "hidpi": args.hidpi,
                       "serial": Int(args.serial), "altwpt": args.altWidthPt, "althpt": args.altHeightPt],
              "primPx": "\(primPxW)x\(primPxH)", "altPx": "\(altPxW)x\(altPxH)"])

logDisplaySnapshot("before-create")
logWindowSnapshot("before-create")

let regErr = CGDisplayRegisterReconfigurationCallback(reconfigCb, nil)
jlog("reconfig-registered", ["error": Int(regErr.rawValue)])

if !createDisplay() {
    jlog("fatal", ["msg": "display creation failed, exiting"])
    exit(1)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 3.0) {
    logDisplaySnapshot("after-create-3s")
    logWindowSnapshot("after-create-3s")
}

// AppKit context: hypothesis - reconfig callbacks and CGDisplayCopyDisplayMode
// for virtual displays need a full WindowServer app connection.
let nsapp = NSApplication.shared
nsapp.setActivationPolicy(.prohibited)
nsapp.finishLaunching()
jlog("appkit-running", [:])
nsapp.run()
jlog("exit", [:])
