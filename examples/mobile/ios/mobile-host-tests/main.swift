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
    check(ledger.poll(3) == 2, "clipboard read ready")
    check(ledger.take(3) == Data("ok".utf8), "clipboard take bytes")
    ledger.close()
    check(ledger.begin(4, nil, 64) == -1, "clipboard closed rejects")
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
    appendBE(UInt32(1)) // 1 node
    pkt.append(contentsOf: [0, 0, 0]) // reserved
    // Node 1: Button "Tap" with bounds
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
    check(tree.nodes[1]?.bounds == GloryAxRect(x0: 10, y0: 20, x1: 110, y1: 60), "accessibility bounds")

    let action = GloryAccessibilityTree.encodeAction(kind: 4, target: 7, text: "hi")
    check(action != nil && action!.count == 17, "accessibility SetValue action packet")
}

print("Glory iOS mobile host Swift ledger tests passed")
