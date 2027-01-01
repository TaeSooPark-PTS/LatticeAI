import ApplicationServices
import Foundation

func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}

func name(_ element: AXUIElement) -> String {
    let names = [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute]
    return names.lazy.compactMap { attribute(element, $0) as? String }.first { !$0.isEmpty } ?? ""
}

func all(_ element: AXUIElement, _ depth: Int = 0) -> [(Int, AXUIElement)] {
    let children = attribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? []
    let inside = children.filter { attribute($0, kAXRoleAttribute) as? String != kAXApplicationRole }
    return [(depth, element)] + inside.flatMap { all($0, depth + 1) }
}

func find(_ wanted: String, in app: AXUIElement) -> AXUIElement? {
    let end = Date().addingTimeInterval(20)
    while Date() < end {
        let windows = attribute(app, kAXWindowsAttribute) as? [AXUIElement] ?? []
        let found = windows.flatMap { all($0) }.first { name($0.1) == wanted }
        if let found { return found.1 }
        Thread.sleep(forTimeInterval: 0.3)
    }
    return nil
}

func need(_ wanted: String, in app: AXUIElement) -> AXUIElement {
    guard let found = find(wanted, in: app) else {
        print("missing: \(wanted)")
        exit(1)
    }
    return found
}

guard AXIsProcessTrusted(), let pid = CommandLine.arguments.dropFirst().first.flatMap({ Int32($0) }) else {
    print("this process may not read other windows")
    exit(2)
}
let app = AXUIElementCreateApplication(pid)
_ = need("Send", in: app)
for window in attribute(app, kAXWindowsAttribute) as? [AXUIElement] ?? [] {
    for (depth, element) in all(window) {
        let role = attribute(element, kAXRoleAttribute) as? String ?? "?"
        print(String(repeating: "  ", count: depth) + role + " " + name(element).debugDescription)
    }
}
_ = need("Message", in: app)
guard AXUIElementPerformAction(need("Settings", in: app), kAXPressAction as CFString) == .success else {
    print("Settings cannot be pressed")
    exit(1)
}
_ = need("Check again", in: app)
print("read and pressed")
