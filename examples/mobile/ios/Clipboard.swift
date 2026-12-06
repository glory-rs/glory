import Foundation

// Bounded protocol-v1 clipboard ledger mirroring Android's ClipboardLedger.
// Keeps at most one physical UIPasteboard operation and at most one result
// record; cancelling a receipt withdraws delivery without refunding physical
// admission until UIKit finishes.
final class GloryClipboardLedger {
    static let maxBytes = 1024 * 1024
    private var claimed = false
    private var closed = false
    private var busy = false
    private var currentId: Int64 = 0
    private var currentStatus: Int64 = 0
    private var currentData: Data? = nil
    private var hasRecord = false

    func protocolVersion() -> Int64 { 1 }

    func claim() -> Bool {
        guard !claimed, !closed else { return false }
        claimed = true
        return true
    }

    func begin(_ id: Int64, _ data: Data?, _ limit: Int64) -> Int64 {
        guard claimed, !closed else { return -1 }
        guard id > 0, limit > 0, limit <= Int64(Self.maxBytes) else { return -6 }
        if let data = data, data.count > Self.maxBytes { return -5 }
        guard !busy, !hasRecord else { return -4 }
        busy = true
        currentId = id
        currentStatus = 0
        currentData = nil
        hasRecord = true
        return 0
    }

    func finishWrite(_ id: Int64, _ error: Int64 = 1) {
        busy = false
        if hasRecord && currentId == id {
            currentStatus = error
        }
    }

    func finishRead(_ id: Int64, _ data: Data?, _ error: Int64 = 2) {
        busy = false
        if hasRecord && currentId == id {
            if error == 2, let data = data {
                currentData = data
                currentStatus = 2
            } else {
                currentData = nil
                currentStatus = error
            }
        }
    }

    func poll(_ id: Int64) -> Int64 {
        guard claimed, !closed, hasRecord, currentId == id else { return -1 }
        let status = currentStatus
        if status != 0 && status != 2 {
            hasRecord = false
            currentData = nil
        }
        return status
    }

    func take(_ id: Int64) -> Data? {
        guard claimed, !closed, hasRecord, currentId == id, currentStatus == 2 else { return nil }
        let data = currentData
        hasRecord = false
        currentData = nil
        currentStatus = 0
        return data
    }

    func cancel(_ id: Int64) {
        if hasRecord && currentId == id {
            hasRecord = false
            currentData = nil
            currentStatus = 0
        }
        // Physical busy permit survives receipt cancellation until UIKit settles.
    }

    func close() {
        closed = true
        hasRecord = false
        currentData = nil
        currentStatus = 0
    }

    func stats() -> Int64 {
        let records: Int64 = hasRecord ? 1 : 0
        let physical: Int64 = busy ? 0x10000 : 0
        return records | physical
    }
}

#if canImport(UIKit) && GLORY_CLIPBOARD_HOST
import UIKit

@MainActor
final class GloryClipboardHost {
    let ledger = GloryClipboardLedger()

    func beginWrite(_ id: Int64, _ bytes: Data) -> Int64 {
        let code = ledger.begin(id, bytes, Int64(GloryClipboardLedger.maxBytes))
        guard code == 0 else { return code }
        guard let text = String(data: bytes, encoding: .utf8) else {
            ledger.finishWrite(id, -3)
            return 0
        }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            UIPasteboard.general.string = text
            self.ledger.finishWrite(id, 1)
        }
        return 0
    }

    func beginRead(_ id: Int64, _ limit: Int64) -> Int64 {
        let code = ledger.begin(id, nil, limit)
        guard code == 0 else { return code }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            guard let text = UIPasteboard.general.string else {
                self.ledger.finishRead(id, nil, -1)
                return
            }
            let raw = Data(text.utf8)
            if raw.count > Int(limit) {
                self.ledger.finishRead(id, nil, -5)
            } else {
                self.ledger.finishRead(id, raw, 2)
            }
        }
        return 0
    }
}
#endif
