import Foundation

// Bounded protocol-v1 iOS file picker/reader ledger mirroring Android's
// FilesLedger. Enforces 1 picker, 4 concurrent reads, 160 open handles,
// 160 KiB metadata budget, and 2 GiB declared bytes without reopening display names.
final class GloryFilesLedger {
    struct Handle {
        let id: Int64
        let size: UInt64
        let name: String
        let mediaType: String
        let url: URL?
        let securityScoped: Bool
        var activeReads: Int = 0
        var released: Bool = false
    }

    private var claimed = false
    private var closed = false
    private var activePickerId: Int64? = nil
    private var pickStatus: [Int64: Int64] = [:]
    private var pickMetadata: [Int64: Data] = [:]
    private var pickHandles: [Int64: [Int64]] = [:]
    private var handles: [Int64: Handle] = [:]
    private var nextHandle: Int64 = 1
    private var readStatus: [Int64: Int64] = [:]
    private var readData: [Int64: Data] = [:]
    private var activeReads = 0
    private var metadataBytes = 0
    private var declaredBytes: UInt64 = 0

    func protocolVersion() -> Int64 { 1 }

    func claim() -> Bool {
        guard !claimed, !closed else { return false }
        claimed = true
        return true
    }

    func beginPick(_ id: Int64, _ configPacket: Data) -> Int64 {
        guard claimed, !closed else { return -6 }
        guard id > 0, configPacket.count >= 32 else { return -7 }
        guard activePickerId == nil else { return -5 }
        activePickerId = id
        pickStatus[id] = 0
        return 0
    }

    func finishPickCancelled(_ id: Int64) {
        if activePickerId == id { activePickerId = nil }
        if pickStatus[id] != nil { pickStatus[id] = 1 }
    }

    func finishPickReady(_ id: Int64, _ items: [(name: String, mediaType: String, size: UInt64, url: URL?, securityScoped: Bool)]) -> Int64 {
        if activePickerId == id { activePickerId = nil }
        guard pickStatus[id] != nil else { return -6 }
        guard (1...32).contains(items.count) else {
            pickStatus[id] = -1
            return -1
        }
        guard handles.count + items.count <= 160 else {
            pickStatus[id] = -5
            return -5
        }
        var addedMeta = 0
        var addedBytes: UInt64 = 0
        var packet = Data()
        var countBE = UInt32(items.count).bigEndian
        packet.append(Data(bytes: &countBE, count: 4))
        var created: [Int64] = []
        for item in items {
            let nameBytes = Data(item.name.utf8)
            let mimeBytes = Data(item.mediaType.utf8)
            addedMeta += nameBytes.count + mimeBytes.count
            addedBytes += item.size
            if metadataBytes + addedMeta > 160 * 1024 {
                pickStatus[id] = -4
                return -4
            }
            if declaredBytes + addedBytes > 2 * (1 << 30) {
                pickStatus[id] = -3
                return -3
            }
            let hid = nextHandle
            nextHandle += 1
            created.append(hid)
            var hidBE = hid.bigEndian
            var sizeBE = item.size.bigEndian
            var nameLenBE = UInt16(nameBytes.count).bigEndian
            var mimeLenBE = UInt16(mimeBytes.count).bigEndian
            packet.append(Data(bytes: &hidBE, count: 8))
            packet.append(Data(bytes: &sizeBE, count: 8))
            packet.append(Data(bytes: &nameLenBE, count: 2))
            packet.append(Data(bytes: &mimeLenBE, count: 2))
            packet.append(nameBytes)
            packet.append(mimeBytes)
        }
        for (idx, item) in items.enumerated() {
            let hid = created[idx]
            handles[hid] = Handle(
                id: hid,
                size: item.size,
                name: item.name,
                mediaType: item.mediaType,
                url: item.url,
                securityScoped: item.securityScoped
            )
        }
        metadataBytes += addedMeta
        declaredBytes += addedBytes
        pickHandles[id] = created
        pickMetadata[id] = packet
        pickStatus[id] = 2
        return 0
    }

    func pollPick(_ id: Int64) -> Int64 {
        guard claimed, !closed, let status = pickStatus[id] else { return -6 }
        return status
    }

    func metadata(_ id: Int64) -> Data? {
        guard claimed, !closed else { return nil }
        return pickMetadata[id]
    }

    func adopt(_ id: Int64) -> Bool {
        guard claimed, !closed, pickStatus[id] == 2 else { return false }
        pickStatus.removeValue(forKey: id)
        pickMetadata.removeValue(forKey: id)
        pickHandles.removeValue(forKey: id)
        return true
    }

    func cancelPick(_ id: Int64) {
        pickStatus.removeValue(forKey: id)
        pickMetadata.removeValue(forKey: id)
        if let pending = pickHandles.removeValue(forKey: id) {
            for hid in pending { release(hid) }
        }
    }

    func beginRead(_ id: Int64, _ file: Int64, _ offset: Int64, _ length: Int64) -> Int64 {
        guard claimed, !closed else { return -6 }
        guard id > 0, offset >= 0, length >= 0, readStatus.count < 4, activeReads < 4 else { return -5 }
        guard var handle = handles[file], !handle.released else { return -6 }
        guard UInt64(offset) + UInt64(length) <= handle.size else { return -3 }
        handle.activeReads += 1
        handles[file] = handle
        activeReads += 1
        readStatus[id] = 0
        return 0
    }

    func finishRead(_ id: Int64, _ file: Int64, _ data: Data?, _ error: Int64 = 2) {
        activeReads = max(0, activeReads - 1)
        if var handle = handles[file] {
            handle.activeReads = max(0, handle.activeReads - 1)
            handles[file] = handle
            if handle.released && handle.activeReads == 0 {
                reclaim(file)
            }
        }
        if readStatus[id] != nil {
            if error == 2, let data = data {
                readData[id] = data
                readStatus[id] = 2
            } else {
                readStatus[id] = error
            }
        }
    }

    func pollRead(_ id: Int64) -> Int64 {
        guard claimed, !closed, let status = readStatus[id] else { return -6 }
        return status
    }

    func takeRead(_ id: Int64) -> Data? {
        guard claimed, !closed, readStatus[id] == 2 else { return nil }
        readStatus.removeValue(forKey: id)
        return readData.removeValue(forKey: id)
    }

    func cancelRead(_ id: Int64) {
        readStatus.removeValue(forKey: id)
        readData.removeValue(forKey: id)
    }

    func release(_ file: Int64) {
        guard var handle = handles[file] else { return }
        handle.released = true
        handles[file] = handle
        if handle.activeReads == 0 {
            reclaim(file)
        }
    }

    private func reclaim(_ file: Int64) {
        guard let handle = handles.removeValue(forKey: file) else { return }
        metadataBytes = max(0, metadataBytes - handle.name.utf8.count - handle.mediaType.utf8.count)
        declaredBytes = declaredBytes >= handle.size ? declaredBytes - handle.size : 0
        if handle.securityScoped, let url = handle.url {
            url.stopAccessingSecurityScopedResource()
        }
    }

    func close() {
        closed = true
        pickStatus.removeAll()
        pickMetadata.removeAll()
        for pending in pickHandles.values {
            for hid in pending { release(hid) }
        }
        pickHandles.removeAll()
        readStatus.removeAll()
        readData.removeAll()
    }

    func stats() -> [Int64] {
        [
            activePickerId == nil ? 0 : 1,
            Int64(readStatus.count),
            Int64(handles.count),
            Int64(pickStatus.count + readStatus.count),
            claimed && !closed ? 1 : 0,
            Int64(activeReads),
            Int64(metadataBytes),
            Int64(declaredBytes),
        ]
    }
}

#if canImport(UIKit) && GLORY_FILES_HOST
import UIKit
import UniformTypeIdentifiers

@MainActor
final class GloryFilesHost: NSObject, UIDocumentPickerDelegate {
    let ledger = GloryFilesLedger()
    private var pendingPickId: Int64?

    func presentPicker(from controller: UIViewController, id: Int64, configPacket: Data, multiple: Bool) -> Int64 {
        let code = ledger.beginPick(id, configPacket)
        guard code == 0 else { return code }
        pendingPickId = id
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: false)
        picker.allowsMultipleSelection = multiple
        picker.delegate = self
        controller.present(picker, animated: true)
        return 0
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        if let id = pendingPickId {
            pendingPickId = nil
            ledger.finishPickCancelled(id)
        }
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let id = pendingPickId else { return }
        pendingPickId = nil
        var items: [(name: String, mediaType: String, size: UInt64, url: URL?, securityScoped: Bool)] = []
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentTypeKey, .nameKey])
            guard values?.isRegularFile == true, let size = values?.fileSize, size >= 0 else {
                if scoped { url.stopAccessingSecurityScopedResource() }
                continue
            }
            let name = values?.name ?? url.lastPathComponent
            let mime = values?.contentType?.preferredMIMEType ?? ""
            items.append((name: name, mediaType: mime, size: UInt64(size), url: url, securityScoped: scoped))
        }
        if ledger.finishPickReady(id, items) != 0 {
            for item in items where item.securityScoped {
                item.url?.stopAccessingSecurityScopedResource()
            }
        }
    }
}
#endif
