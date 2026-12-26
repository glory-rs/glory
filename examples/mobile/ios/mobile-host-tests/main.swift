import Foundation

func check(_ condition: Bool, _ message: String) {
    if !condition {
        fputs("FAIL: \(message)\n", stderr)
        exit(1)
    }
}

// 1. Clipboard ledger tests
do {
    let ledger = GloryClipboardLedger()
    check(ledger.protocolVersion() == 1, "clipboard protocol version")
    check(ledger.claim(), "clipboard first claim")
    check(!ledger.claim(), "clipboard double claim rejected")
    check(ledger.begin(1, nil, 64) == 0, "clipboard read admitted")
    check(ledger.stats() == 0x10001, "clipboard stats pending + busy")
    ledger.cancel(1)
    check(ledger.stats() == 0x10000, "clipboard cancel preserves physical permit")
    check(ledger.begin(2, Data("hi".utf8), 64) == -4, "clipboard rejects while busy")
    ledger.finishRead(1, Data("discarded".utf8), 2)
    check(ledger.stats() == 0, "clipboard settled after cancelled read")
    check(ledger.begin(3, nil, 64) == 0, "clipboard read after settle")
    ledger.finishRead(3, Data("ok".utf8), 2)
    // Undrained completed reply must reject a concurrent second request.
    check(ledger.begin(4, Data("clobber".utf8), 64) == -4, "clipboard rejects while reply undrained")
    check(ledger.poll(3) == 2, "clipboard read ready")
    check(ledger.take(3) == Data("ok".utf8), "clipboard take bytes")
    ledger.close()
    check(ledger.begin(5, nil, 64) == -1, "clipboard closed rejects")
}

// 2. Files ledger tests
do {
    let ledger = GloryFilesLedger()
    check(ledger.protocolVersion() == 1, "files protocol version")
    check(ledger.claim(), "files first claim")
    check(!ledger.claim(), "files double claim rejected")
    let cfg = Data(repeating: 0, count: 32)
    check(ledger.beginPick(1, cfg) == 0, "files pick admitted")
    check(ledger.beginPick(2, cfg) == -5, "files concurrent pick busy")
    check(
        ledger.finishPickReady(1, [(name: "a.txt", mediaType: "text/plain", size: 5, url: nil, securityScoped: false)]) == 0,
        "files pick ready"
    )
    check(ledger.pollPick(1) == 2, "files pollPick ready")
    check(ledger.metadata(1) != nil, "files metadata present")
    check(ledger.adopt(1), "files adopt")
    check(ledger.stats()[2] == 1, "files 1 handle live")
    check(ledger.beginRead(2, 1, 0, 5) == 0, "files beginRead")
    ledger.release(1)
    // Handle stays live until active read finishes.
    check(ledger.stats()[2] == 1, "files handle retained while active read in flight")
    ledger.finishRead(2, 1, Data("hello".utf8), 2)
    check(ledger.stats()[2] == 0, "files handle reclaimed after read settles")
    check(ledger.takeRead(2) == Data("hello".utf8), "files takeRead")
    ledger.close()
}

// 3. Accessibility protocol decoder/encoder tests
do {
    var pkt = Data()
    func appendBE(_ v: UInt32) { var x = v.bigEndian; pkt.append(Data(bytes: &x, count: 4)) }
    func appendBE(_ v: UInt64) { var x = v.bigEndian; pkt.append(Data(bytes: &x, count: 8)) }
    func appendBE(_ v: UInt16) { var x = v.bigEndian; pkt.append(Data(bytes: &x, count: 2)) }
    appendBE(UInt32(1)) // version
    pkt.append(1) // has_tree
    appendBE(UInt64(0)) // root
    appendBE(UInt64(1)) // focus
    appendBE(UInt32(2)) // 2 nodes (root + button)
    pkt.append(contentsOf: [0, 0, 0]) // reserved
    // Node 0: Window root with scale 2x + safe-area (10, 20) and child 1
    appendBE(UInt64(0))
    appendBE(UInt16(1)) // Window
    appendBE(GloryAccessibilityTree.flagHasTransform)
    appendBE(UInt32(0)) // actions
    appendBE(Double(2.0).bitPattern)
    appendBE(Double(0.0).bitPattern)
    appendBE(Double(0.0).bitPattern)
    appendBE(Double(2.0).bitPattern)
    appendBE(Double(10.0).bitPattern)
    appendBE(Double(20.0).bitPattern)
    appendBE(UInt16(0)); appendBE(UInt16(0)); appendBE(UInt16(0))
    appendBE(UInt32(1)); appendBE(UInt64(1))
    // Node 1: Button "Tap" with logical bounds (10, 20, 110, 60)
    appendBE(UInt64(1))
    appendBE(UInt16(6)) // Button
    appendBE(GloryAccessibilityTree.flagHasBounds)
    appendBE(UInt32(3)) // Click | Focus
    appendBE(Double(10.0).bitPattern)
    appendBE(Double(20.0).bitPattern)
    appendBE(Double(110.0).bitPattern)
    appendBE(Double(60.0).bitPattern)
    appendBE(UInt16(3)); pkt.append(Data("Tap".utf8))
    appendBE(UInt16(0)) // value
    appendBE(UInt16(0)) // desc
    appendBE(UInt32(0)) // children

    let tree = GloryAccessibilityTree()
    check(tree.applyUpdate(pkt), "accessibility tree applies valid v1 packet")
    check(tree.focusId == 1, "accessibility focusId")
    check(tree.nodes[1]?.label == "Tap", "accessibility node label")
    check(tree.resolvedBounds(for: 1) == GloryAxRect(x0: 30, y0: 60, x1: 230, y1: 140), "initial root transform projected")

    // Hosts can pass a packet directly from a framed buffer without copying it.
    var frame = Data([0, 0, 0, 1])
    frame.append(pkt)
    frame.append(0)
    let payload = frame.dropFirst(4).dropLast()
    let slicedTree = GloryAccessibilityTree()
    check(payload.startIndex != 0, "framed AX packet has a nonzero start index")
    check(slicedTree.applyUpdate(payload), "AX decoder accepts a sliced packet")
    check(slicedTree.nodes == tree.nodes && slicedTree.focusId == tree.focusId, "sliced AX packet decodes identically")
    check(!slicedTree.applyUpdate(payload.dropLast()), "truncated AX slice is rejected")
    check(slicedTree.nodes == tree.nodes, "truncated AX slice leaves the tree intact")

    // Incremental update changing ONLY root transform (omitting child 1) must reproject child 1.
    var reScale = Data()
    func appendRS(_ v: UInt32) { var x = v.bigEndian; reScale.append(Data(bytes: &x, count: 4)) }
    func appendRS(_ v: UInt64) { var x = v.bigEndian; reScale.append(Data(bytes: &x, count: 8)) }
    func appendRS(_ v: UInt16) { var x = v.bigEndian; reScale.append(Data(bytes: &x, count: 2)) }
    appendRS(UInt32(1))
    reScale.append(0) // incremental
    appendRS(UInt64(0))
    appendRS(UInt64(1))
    appendRS(UInt32(1)) // root only
    reScale.append(contentsOf: [0, 0, 0])
    appendRS(UInt64(0))
    appendRS(UInt16(1))
    appendRS(GloryAccessibilityTree.flagHasTransform)
    appendRS(UInt32(0))
    appendRS(Double(3.0).bitPattern)
    appendRS(Double(0.0).bitPattern)
    appendRS(Double(0.0).bitPattern)
    appendRS(Double(3.0).bitPattern)
    appendRS(Double(0.0).bitPattern)
    appendRS(Double(50.0).bitPattern)
    appendRS(UInt16(0)); appendRS(UInt16(0)); appendRS(UInt16(0))
    appendRS(UInt32(1)); appendRS(UInt64(1))
    check(tree.applyUpdate(reScale), "root-only transform update applies")
    check(tree.resolvedBounds(for: 1) == GloryAxRect(x0: 30, y0: 110, x1: 330, y1: 230), "omitted child reprojected under new root transform")

    // Incremental update removing child 1 from root must prune node 1 from cache.
    var inc = Data()
    func appendInc(_ v: UInt32) { var x = v.bigEndian; inc.append(Data(bytes: &x, count: 4)) }
    func appendInc(_ v: UInt64) { var x = v.bigEndian; inc.append(Data(bytes: &x, count: 8)) }
    func appendInc(_ v: UInt16) { var x = v.bigEndian; inc.append(Data(bytes: &x, count: 2)) }
    appendInc(UInt32(1))
    inc.append(0) // incremental (has_tree = 0)
    appendInc(UInt64(0))
    appendInc(UInt64(0))
    appendInc(UInt32(1)) // updated root with 0 children
    inc.append(contentsOf: [0, 0, 0])
    appendInc(UInt64(0))
    appendInc(UInt16(1))
    appendInc(UInt32(0))
    appendInc(UInt32(0))
    appendInc(UInt16(0)); appendInc(UInt16(0)); appendInc(UInt16(0))
    appendInc(UInt32(0)) // no children
    check(tree.applyUpdate(inc), "incremental AX update applies")
    check(tree.nodes.count == 1 && tree.nodes[1] == nil, "unreachable removed node pruned")

    let action = GloryAccessibilityTree.encodeAction(kind: 4, target: 7, text: "hi")
    check(action != nil && action!.count == 17, "accessibility SetValue action packet")
}

// 4. VoiceOver must only forward available and advertised actions.
do {
    let click = GloryAccessibilityTree.encodeAction(kind: 1, target: 42)
    let focus = GloryAccessibilityTree.encodeAction(kind: 2, target: 42)
    check(click != nil && focus != nil && click != focus, "distinct action packets")
    for flags: UInt32 in [0, GloryAccessibilityTree.flagHidden, GloryAccessibilityTree.flagDisabled,
                          GloryAccessibilityTree.flagSelected] {
        for mask: UInt32 in [0, 1, 2, 3, 4, 8] {
            let node = GloryAxNode(
                id: 42, roleCode: 6, flags: flags, actions: mask,
                bounds: nil, transform: nil, label: "Tap", value: "", description: "", children: []
            )
            let available = flags == 0 || flags == GloryAccessibilityTree.flagSelected
            let canClick = available && (mask == 1 || mask == 3)
            let canFocus = available && (mask == 2 || mask == 3)
            check(node.actionPacket(.click) == (canClick ? click : nil), "click capability")
            check(node.actionPacket(.focus) == (canFocus ? focus : nil), "focus capability")
        }
    }
}

print("Glory iOS mobile host Swift ledger tests passed")
