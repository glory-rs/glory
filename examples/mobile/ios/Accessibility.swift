import Foundation

// Bounded protocol-v1 accessibility tree decoder and action encoder matching
// `glory_apace::mobile_accessibility::{encode_tree_update, decode_action_request}`.
struct GloryAxRect: Equatable {
    let x0: Double
    let y0: Double
    let x1: Double
    let y1: Double
}

struct GloryAxNode: Equatable {
    let id: UInt64
    let roleCode: UInt16
    let flags: UInt32
    let actions: UInt32
    let bounds: GloryAxRect?
    let transform: [Double]?
    let label: String
    let value: String
    let description: String
    let children: [UInt64]

    // Protocol-v1 action kinds and node capability bits are separate fields.
    enum Action: UInt8 {
        case click = 1
        case focus = 2

        var mask: UInt32 {
            switch self {
            case .click: return 1 << 0
            case .focus: return 1 << 1
            }
        }
    }

    func actionPacket(_ action: Action) -> Data? {
        let unavailable = GloryAccessibilityTree.flagHidden | GloryAccessibilityTree.flagDisabled
        guard flags & unavailable == 0, actions & action.mask != 0 else { return nil }
        return GloryAccessibilityTree.encodeAction(kind: action.rawValue, target: id)
    }
}

final class GloryAccessibilityTree {
    static let protocolVersion: UInt32 = 1
    static let flagHasBounds: UInt32 = 1 << 12
    static let flagHasTransform: UInt32 = 1 << 13
    static let flagHidden: UInt32 = 1 << 0
    static let flagDisabled: UInt32 = 1 << 1
    static let flagSelected: UInt32 = 1 << 2

    private(set) var rootId: UInt64 = 0
    private(set) var focusId: UInt64 = 0
    private(set) var nodes: [UInt64: GloryAxNode] = [:]

    func applyUpdate(_ data: Data) -> Bool {
        var offset = data.startIndex
        func readBytes(_ count: Int) -> Data? {
            guard count >= 0, count <= data.endIndex - offset else { return nil }
            let slice = data.subdata(in: offset..<(offset + count))
            offset += count
            return slice
        }
        func readU8() -> UInt8? { readBytes(1)?.first }
        func readU16() -> UInt16? {
            guard let b = readBytes(2) else { return nil }
            return (UInt16(b[0]) << 8) | UInt16(b[1])
        }
        func readU32() -> UInt32? {
            guard let b = readBytes(4) else { return nil }
            return (UInt32(b[0]) << 24) | (UInt32(b[1]) << 16) | (UInt32(b[2]) << 8) | UInt32(b[3])
        }
        func readU64() -> UInt64? {
            guard let b = readBytes(8) else { return nil }
            var v: UInt64 = 0
            for byte in b { v = (v << 8) | UInt64(byte) }
            return v
        }
        func readF64() -> Double? {
            guard let bits = readU64() else { return nil }
            let val = Double(bitPattern: bits)
            return val.isFinite ? val : nil
        }
        func readString() -> String? {
            guard let len = readU16(), len <= 16 * 1024, let raw = readBytes(Int(len)) else { return nil }
            return String(data: raw, encoding: .utf8)
        }

        guard let version = readU32(), version == Self.protocolVersion else { return false }
        guard let hasTree = readU8(), hasTree <= 1 else { return false }
        guard let nextRoot = readU64(), let nextFocus = readU64() else { return false }
        guard let count = readU32(), count <= 4096 else { return false }
        guard readBytes(3) != nil else { return false }

        var parsed: [GloryAxNode] = []
        parsed.reserveCapacity(Int(count))
        for _ in 0..<count {
            guard let id = readU64(),
                  let roleCode = readU16(),
                  let flags = readU32(),
                  let actions = readU32() else { return false }
            var bounds: GloryAxRect? = nil
            if (flags & Self.flagHasBounds) != 0 {
                guard let x0 = readF64(), let y0 = readF64(), let x1 = readF64(), let y1 = readF64() else {
                    return false
                }
                bounds = GloryAxRect(x0: x0, y0: y0, x1: x1, y1: y1)
            }
            var transform: [Double]? = nil
            if (flags & Self.flagHasTransform) != 0 {
                guard let a = readF64(), let b = readF64(), let c = readF64(),
                      let d = readF64(), let e = readF64(), let f = readF64() else {
                    return false
                }
                transform = [a, b, c, d, e, f]
            }
            guard let label = readString(),
                  let value = readString(),
                  let desc = readString(),
                  let childCount = readU32(),
                  childCount <= 2048 else { return false }
            var children: [UInt64] = []
            children.reserveCapacity(Int(childCount))
            for _ in 0..<childCount {
                guard let cid = readU64() else { return false }
                children.append(cid)
            }
            parsed.append(GloryAxNode(
                id: id,
                roleCode: roleCode,
                flags: flags,
                actions: actions,
                bounds: bounds,
                transform: transform,
                label: label,
                value: value,
                description: desc,
                children: children
            ))
        }
        guard offset == data.endIndex else { return false }
        if hasTree == 1 {
            nodes.removeAll(keepingCapacity: true)
            rootId = nextRoot
        }
        focusId = nextFocus
        for node in parsed {
            nodes[node.id] = node
        }
        pruneUnreachable()
        return true
    }

    private func pruneUnreachable() {
        guard nodes[rootId] != nil else {
            nodes.removeAll(keepingCapacity: true)
            return
        }
        var reachable: Set<UInt64> = []
        var stack: [UInt64] = [rootId]
        while let current = stack.popLast() {
            guard reachable.insert(current).inserted, let node = nodes[current] else { continue }
            for child in node.children where !reachable.contains(child) {
                stack.append(child)
            }
        }
        if reachable.count < nodes.count {
            nodes = nodes.filter { reachable.contains($0.key) }
        }
    }

    /// Project a node's logical bounds through the current root affine transform
    /// (viewport scale + safe-area translation) so omitted descendants stay
    /// accurate when only the root transform updates.
    func resolvedBounds(for nodeId: UInt64) -> GloryAxRect? {
        guard let node = nodes[nodeId], let rect = node.bounds else { return nil }
        guard nodeId != rootId, let c = nodes[rootId]?.transform, c.count == 6 else {
            return rect
        }
        let corners = [
            (c[0] * rect.x0 + c[2] * rect.y0 + c[4], c[1] * rect.x0 + c[3] * rect.y0 + c[5]),
            (c[0] * rect.x1 + c[2] * rect.y0 + c[4], c[1] * rect.x1 + c[3] * rect.y0 + c[5]),
            (c[0] * rect.x0 + c[2] * rect.y1 + c[4], c[1] * rect.x0 + c[3] * rect.y1 + c[5]),
            (c[0] * rect.x1 + c[2] * rect.y1 + c[4], c[1] * rect.x1 + c[3] * rect.y1 + c[5]),
        ]
        guard let x0 = corners.map(\.0).min(),
              let y0 = corners.map(\.1).min(),
              let x1 = corners.map(\.0).max(),
              let y1 = corners.map(\.1).max() else { return rect }
        return GloryAxRect(x0: x0, y0: y0, x1: x1, y1: y1)
    }

    static func encodeAction(kind: UInt8, target: UInt64, text: String? = nil) -> Data? {
        var out = Data()
        var versionBE = protocolVersion.bigEndian
        out.append(Data(bytes: &versionBE, count: 4))
        out.append(kind)
        var targetBE = target.bigEndian
        out.append(Data(bytes: &targetBE, count: 8))
        if kind == 4 {
            let raw = Data((text ?? "").utf8)
            guard raw.count <= 16 * 1024 else { return nil }
            var lenBE = UInt16(raw.count).bigEndian
            out.append(Data(bytes: &lenBE, count: 2))
            out.append(raw)
        }
        return out
    }
}

#if canImport(UIKit) && GLORY_ACCESSIBILITY_HOST
import UIKit

@MainActor
final class GloryVoiceOverElement: UIAccessibilityElement {
    private let node: GloryAxNode
    var nodeId: UInt64 { node.id }
    private let onAction: (Data) -> Void

    init(container: Any, node: GloryAxNode, resolvedBounds: GloryAxRect? = nil, containerScale: CGFloat? = nil, onAction: @escaping (Data) -> Void) {
        self.node = node
        self.onAction = onAction
        super.init(accessibilityContainer: container)
        self.isAccessibilityElement = (node.flags & GloryAccessibilityTree.flagHidden) == 0
        self.accessibilityLabel = node.label.isEmpty ? nil : node.label
        self.accessibilityValue = node.value.isEmpty ? nil : node.value
        self.accessibilityHint = node.description.isEmpty ? nil : node.description
        if let rect = resolvedBounds ?? node.bounds {
            let resolvedScale = containerScale ?? (container as? UIView)?.contentScaleFactor ?? 1.0
            let scale = resolvedScale > 0 ? resolvedScale : 1.0
            self.accessibilityFrameInContainerSpace = CGRect(
                x: CGFloat(rect.x0) / scale,
                y: CGFloat(rect.y0) / scale,
                width: max(0, CGFloat(rect.x1 - rect.x0) / scale),
                height: max(0, CGFloat(rect.y1 - rect.y0) / scale)
            )
        }
        var traits: UIAccessibilityTraits = .none
        switch node.roleCode {
        case 5: traits.insert(.header)
        case 6: traits.insert(.button)
        case 7: traits.insert(.link)
        case 8: traits.insert(.image)
        case 4, 44: traits.insert(.staticText)
        default: break
        }
        if (node.flags & GloryAccessibilityTree.flagDisabled) != 0 {
            traits.insert(.notEnabled)
        }
        if (node.flags & GloryAccessibilityTree.flagSelected) != 0 {
            traits.insert(.selected)
        }
        self.accessibilityTraits = traits
    }

    override func accessibilityActivate() -> Bool {
        guard let packet = node.actionPacket(.click) else {
            return false
        }
        onAction(packet)
        return true
    }

    override func accessibilityElementDidBecomeFocused() {
        if let packet = node.actionPacket(.focus) {
            onAction(packet)
        }
    }
}
#endif
