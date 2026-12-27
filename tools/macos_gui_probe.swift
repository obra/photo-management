// Tiny, non-prompting public-API driver for the dedicated, disposable CI VM.
// Never changes system accessibility/privacy settings. No arbitrary key or AX action.
import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

func emit(_ value: [String: Any]) {
    do {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        print(String(decoding: data, as: UTF8.self))
    } catch {
        print("{\"error\":\"could not encode probe response\"}")
        exit(2)
    }
}

func frontmost() -> Int32? {
    NSWorkspace.shared.frontmostApplication?.processIdentifier
}

func windows(_ pid: Int32?) -> [[String: Any]]? {
    guard let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] else { return nil }
    return all.compactMap { entry in
        guard let owner = (entry[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
              pid == nil || owner == pid,
              (entry[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
              let number = (entry[kCGWindowNumber as String] as? NSNumber)?.uint32Value,
              let b = entry[kCGWindowBounds as String] as? [String: Any],
              let x = (b["X"] as? NSNumber)?.doubleValue,
              let y = (b["Y"] as? NSNumber)?.doubleValue,
              let w = (b["Width"] as? NSNumber)?.doubleValue,
              let h = (b["Height"] as? NSNumber)?.doubleValue,
              [x, y, w, h].allSatisfy({ $0.isFinite }), w > 0, h > 0
        else { return nil }
        // optionOnScreenOnly is independent of Accessibility permission.
        return ["id": number, "bounds": [x, y, w, h]]
    }
}

// An AX call may report a temporarily incomplete tree. Unsupported/no-value
// attributes are ordinary; transport, stale element, trust and other errors
// are not evidence that a control is absent. Also never inspect foreign nodes.
final class AXReads {
    let pid: pid_t
    private(set) var errors: [String: Int] = [:]
    private(set) var foreignNodes = 0
    var incomplete: Bool { !errors.isEmpty || foreignNodes > 0 }

    init(pid: pid_t) { self.pid = pid }

    func owns(_ el: AXUIElement) -> Bool {
        var owner: pid_t = 0
        let status = AXUIElementGetPid(el, &owner)
        guard status == .success else {
            errors["pid:" + String(status.rawValue), default: 0] += 1
            return false
        }
        guard owner == pid else { foreignNodes += 1; return false }
        return true
    }

    func attr(_ el: AXUIElement, _ name: String) -> CFTypeRef? {
        guard owns(el) else { return nil }
        var value: CFTypeRef?
        let err = AXUIElementCopyAttributeValue(el, name as CFString, &value)
        switch err {
        case .success: return value
        case .attributeUnsupported, .noValue: return nil
        default:
            // Includes cannotComplete, apiDisabled, invalidUIElement,
            // failure and any unexpected error: never a complete tree.
            errors[name + ":" + String(err.rawValue), default: 0] += 1
            return nil
        }
    }
    func str(_ el: AXUIElement, _ name: String) -> String {
        (attr(el, name) as? String) ?? ""
    }
    func nodes(_ el: AXUIElement, _ name: String) -> [AXUIElement] {
        guard let value = attr(el, name) else { return [] }
        guard let values = value as? [AXUIElement] else {
            errors[name + ":unexpectedType", default: 0] += 1
            return []
        }
        return values.filter { owns($0) }
    }
    func single(_ el: AXUIElement, _ name: String) -> AXUIElement? {
        guard let value = attr(el, name) else { return nil }
        guard CFGetTypeID(value) == AXUIElementGetTypeID() else {
            errors[name + ":unexpectedType", default: 0] += 1
            return nil
        }
        let node = unsafeBitCast(value, to: AXUIElement.self)
        return owns(node) ? node : nil
    }
}

struct Node {
    let element: AXUIElement
    let role: String
    let title: String
    let desc: String
    let help: String
    // Position of the actual parent in this single bounded AXChildren walk.
    // No flattening of same-named but distinct elements.
    let parentIndex: Int?
    var labels: [String] { [title, desc].filter { !$0.isEmpty } }
    var publicData: [String: Any] { ["role": role, "title": title, "description": desc, "help": help] }
}

// Bounded search only of the exact app's main/focused window, not global AX.
func tree(_ root: AXUIElement, _ reads: AXReads, limit: Int = 700)
    -> (nodes: [Node], truncated: Bool, ambiguousAncestry: Bool) {
    var todo: [(AXUIElement, Int, Int?)] = [(root, 0, nil)]
    var result: [Node] = []
    let deadline = Date().addingTimeInterval(7)
    var truncated = false
    var ambiguousAncestry = false
    while let (element, depth, parentIndex) = todo.popLast() {
        if result.count >= limit || Date() >= deadline { truncated = true; break }
        guard reads.owns(element) else { continue }
        // Same actual element referred to twice by its parent is not two
        // controls. Distinct AX elements with the same title are kept.
        if let previous = result.firstIndex(where: { CFEqual($0.element, element) }) {
            // Multiple parents or cycles cannot establish unique ancestry.
            if result[previous].parentIndex != parentIndex { ambiguousAncestry = true }
            continue
        }
        let index = result.count
        result.append(Node(element: element, role: reads.str(element, kAXRoleAttribute),
                           title: reads.str(element, kAXTitleAttribute), desc: reads.str(element, kAXDescriptionAttribute),
                           help: reads.str(element, kAXHelpAttribute), parentIndex: parentIndex))
        let children = reads.nodes(element, kAXChildrenAttribute)
        if depth >= 14 { truncated = truncated || !children.isEmpty; continue }
        for child in children.reversed() { todo.append((child, depth + 1, index)) }
    }
    return (result, truncated, ambiguousAncestry)
}

let workspaceRoles = Set(["AXButton", "AXCheckBox", "AXRadioButton"])
let workspaceNames = Set(["Library", "Review", "Develop", "Archive"])

// The ancestors are positions in the same real, ownership-checked walk.
// A node belongs to Workspaces only through its actual AXChildren path.
func ancestorIndices(_ index: Int, _ nodes: [Node]) -> [Int] {
    var at = nodes[index].parentIndex
    var ancestors: [Int] = []
    while let parent = at {
        ancestors.append(parent)
        at = nodes[parent].parentIndex
    }
    return Array(ancestors.reversed())
}

func nodeData(_ index: Int, _ nodes: [Node]) -> [String: Any] {
    var data = nodes[index].publicData
    data["nodeIndex"] = index
    data["ancestorIndices"] = ancestorIndices(index, nodes)
    return data
}

struct WorkspaceScope {
    let toolbarIndices: [Int]
    let matching: [Int]
    let inside: [Int]
    let outside: [Int]

    var publicData: [String: Any] {
        ["toolbarIndices": toolbarIndices, "inside": inside, "outside": outside]
    }
}

func workspaceScope(_ nodes: [Node]) -> WorkspaceScope {
    let toolbars = nodes.indices.filter {
        nodes[$0].role == "AXToolbar" && nodes[$0].labels.contains("Workspaces")
    }
    let matching = nodes.indices.filter {
        workspaceRoles.contains(nodes[$0].role) && nodes[$0].labels.contains(where: workspaceNames.contains)
    }
    // An absent or ambiguous toolbar has no authorized inside controls.
    guard toolbars.count == 1 else {
        return WorkspaceScope(toolbarIndices: toolbars, matching: matching, inside: [], outside: matching)
    }
    let toolbar = toolbars[0]
    let inside = matching.filter { ancestorIndices($0, nodes).contains(toolbar) }
    let outside = matching.filter { !ancestorIndices($0, nodes).contains(toolbar) }
    return WorkspaceScope(toolbarIndices: toolbars, matching: matching, inside: inside, outside: outside)
}

func axRoot(_ pid: Int32, _ reads: AXReads) -> AXUIElement? {
    let app = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(app, 0.20)
    return reads.single(app, kAXFocusedWindowAttribute) ?? reads.single(app, kAXMainWindowAttribute)
        ?? reads.nodes(app, kAXWindowsAttribute).first
}

let args = CommandLine.arguments
guard args.count >= 2 else { emit(["error": "missing verb"]); exit(2) }
if args[1] == "preflight" {
    let session = CGSessionCopyCurrentDictionary() as? [String: Any]
    // CGSession dictionary keys are not all guaranteed. Python also checks
    // IOConsoleLocked where available; absence is not evidence of unlock.
    let locked = (session?["CGSSessionScreenIsLocked"] as? NSNumber)?.boolValue
    let console = (session?[kCGSessionOnConsoleKey as String] as? NSNumber)?.boolValue
    let list = windows(nil)
    let display = CGMainDisplayID()
    emit(["guiSession": session != nil, "windowServer": list != nil,
          "displayActive": CGDisplayIsActive(display) != 0,
          "locked": locked.map { $0 as Any } ?? NSNull(),
          "onConsole": console.map { $0 as Any } ?? NSNull(),
          "axTrusted": AXIsProcessTrusted(), "postEvent": CGPreflightPostEventAccess(),
          "screenCapture": CGPreflightScreenCaptureAccess()])
    exit(0)
}
guard args.count >= 4, let pid = Int32(args[2]), pid > 1, args[3].hasPrefix("/") else {
    emit(["error": "invalid process id or expected executable path"]); exit(2)
}
guard let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated else {
    emit(["alive": false]); exit(0)
}
let bundle = app.bundleURL?.resolvingSymlinksInPath().path
let executable = app.executableURL?.resolvingSymlinksInPath().path
let expected = URL(fileURLWithPath: args[3]).resolvingSymlinksInPath().path

// Re-read the live process identity immediately before any native action.
// An initial observation, matching product name or stale PID is not enough.
func exactProcess() -> NSRunningApplication? {
    guard let current = NSRunningApplication(processIdentifier: pid), !current.isTerminated,
          current.processIdentifier == pid,
          current.executableURL?.resolvingSymlinksInPath().path == expected
    else { return nil }
    return current
}

switch args[1] {
case "observe":
    let observed = windows(pid)
    emit(["alive": true, "pid": pid, "bundle": bundle.map { $0 as Any } ?? NSNull(),
          "executable": executable.map { $0 as Any } ?? NSNull(),
          "frontmost": frontmost().map { $0 as Any } ?? NSNull(),
          "windowServer": observed != nil,
          "windows": observed ?? []])
case "activate":
    // Supported activation only. The caller must verify frontmost after it;
    // the return flag alone does not prove keyboard ownership.
    guard let current = exactProcess() else { emit(["blocked": "exact process identity unavailable"]); exit(0) }
    emit(["requested": current.activate(options: []), "frontmost": frontmost().map { $0 as Any } ?? NSNull()])
case "ax":
    guard AXIsProcessTrusted(), exactProcess() != nil else { emit(["blocked": "Accessibility trust or exact process identity unavailable"]); exit(0) }
    guard frontmost() == pid else { emit(["blocked": "app is not frontmost"]); exit(0) }
    let reads = AXReads(pid: pid)
    guard let root = axRoot(pid, reads) else {
        emit(["windowVended": false, "incomplete": reads.incomplete, "axErrors": reads.errors,
              "foreignNodesRejected": reads.foreignNodes]); exit(0)
    }
    let t = tree(root, reads)
    let axApp = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(axApp, 0.20)
    let menu = reads.single(axApp, kAXMenuBarAttribute).map { reads.nodes($0, kAXChildrenAttribute) } ?? []
    let menuLabels = menu.map { reads.str($0, kAXTitleAttribute) }
    let scope = workspaceScope(t.nodes)
    emit(["windowVended": true, "nodeCount": t.nodes.count, "truncated": t.truncated,
          "ambiguousAncestry": t.ambiguousAncestry,
          "stillFrontmost": frontmost() == pid, "incomplete": reads.incomplete, "axErrors": reads.errors,
          "foreignNodesRejected": reads.foreignNodes,
          "workspaceButtons": scope.matching.map { nodeData($0, t.nodes) },
          "workspaceScope": scope.publicData,
          "outsideWorkspaceButtons": scope.outside.map { nodeData($0, t.nodes) },
          "toolbars": t.nodes.indices.filter { t.nodes[$0].role == "AXToolbar" }.map { nodeData($0, t.nodes) },
          "menuLabels": menuLabels])
case "press":
    guard args.count == 5, workspaceNames.contains(args[4]) else {
        emit(["error": "only an exact workspace label is allowed"]); exit(2)
    }
    guard AXIsProcessTrusted(), exactProcess() != nil, frontmost() == pid else {
        emit(["blocked": "AX trust or exact frontmost PID unavailable"]); exit(0)
    }
    let reads = AXReads(pid: pid)
    guard let root = axRoot(pid, reads) else {
        emit(["blocked": "AX window not vended", "axErrors": reads.errors]); exit(0)
    }
    let t = tree(root, reads)
    guard !reads.incomplete, !t.truncated, !t.ambiguousAncestry else {
        emit(["blocked": "AX tree incomplete or ancestry ambiguous", "axErrors": reads.errors,
              "foreignNodesRejected": reads.foreignNodes]); exit(0)
    }
    let scope = workspaceScope(t.nodes)
    guard scope.toolbarIndices.count == 1 else {
        emit(["error": "Workspaces AXToolbar not uniquely resolved", "workspaceScope": scope.publicData]); exit(0)
    }
    // All four controls must be represented exactly once in the real
    // toolbar, with a single exact workspace name on each.
    var targets: [String: Node] = [:]
    for index in scope.inside {
        let node = t.nodes[index]
        let labels = Set(node.labels).intersection(workspaceNames)
        guard labels.count == 1, let name = labels.first, targets[name] == nil else {
            emit(["error": "ambiguous workspace AX controls in Workspaces toolbar", "workspaceScope": scope.publicData]); exit(0)
        }
        targets[name] = node
    }
    guard Set(targets.keys) == workspaceNames, let target = targets[args[4]],
          frontmost() == pid, exactProcess() != nil else {
        emit(["error": "workspace AX target was not uniquely resolved in a complete frontmost toolbar",
              "workspaceScope": scope.publicData]); exit(0)
    }
    var actualOwner: pid_t = 0
    guard AXUIElementGetPid(target.element, &actualOwner) == .success, actualOwner == pid,
          frontmost() == pid, exactProcess() != nil
    else { emit(["blocked": "AX target or process ownership changed"]); exit(0) }
    let status = AXUIElementPerformAction(target.element, kAXPressAction as CFString)
    // Never retry a non-success action: even cannotComplete may have acted.
    emit(["sent": status == .success, "axError": status.rawValue])
case "key":
    guard args.count == 5, ["cmd1", "cmd2"].contains(args[4]) else {
        emit(["error": "only Cmd+1 / Cmd+2 are allowed"]); exit(2)
    }
    guard AXIsProcessTrusted(), CGPreflightPostEventAccess(), exactProcess() != nil, frontmost() == pid else {
        emit(["blocked": "event permission or exact frontmost PID unavailable"]); exit(0)
    }
    let code: CGKeyCode = args[4] == "cmd1" ? 18 : 19
    guard let src = CGEventSource(stateID: .combinedSessionState),
          let down = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: true),
          let up = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: false)
    else { emit(["error": "CGEvent creation failed"]); exit(0) }
    down.flags = .maskCommand
    up.flags = .maskCommand
    // PID-targeted operating-system event delivery, never global HID posting.
    // Frontmost checks alone cannot make a global event safe against focus
    // theft between the check and post. Both events target only the verified
    // process; relinquish key-up if that process identity is no longer valid.
    guard frontmost() == pid, exactProcess() != nil else { emit(["blocked": "focus or identity changed before post"]); exit(0) }
    down.postToPid(pid)
    guard exactProcess() != nil else {
        emit(["error": "process identity changed after key-down; key-up not sent"]); exit(0)
    }
    up.postToPid(pid)
    emit(["sent": true, "method": "CGEvent.postToPid", "frontmostAfter": frontmost().map { $0 as Any } ?? NSNull()])
default:
    emit(["error": "unknown verb"]); exit(2)
}
