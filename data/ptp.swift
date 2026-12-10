import Foundation
import ImageCaptureCore

private enum PtpOp {
    static let fwWrite: UInt16 = 0x9505
    static let eosTrigger: UInt16 = 0x910F
}

private func fail(_ code: Int32, _ msg: String) -> Never {
    fputs("error: \(msg)\n", stderr)
    exit(code)
}

private extension Data {
    func u16le(_ o: Int) -> UInt16 {
        UInt16(self[o]) | (UInt16(self[o + 1]) << 8)
    }

    func u32le(_ o: Int) -> UInt32 {
        UInt32(self[o])
            | (UInt32(self[o + 1]) << 8)
            | (UInt32(self[o + 2]) << 16)
            | (UInt32(self[o + 3]) << 24)
    }

    mutating func putU16(_ v: UInt16) {
        append(UInt8(v & 0xFF))
        append(UInt8((v >> 8) & 0xFF))
    }

    mutating func putU32(_ v: UInt32) {
        append(UInt8(v & 0xFF))
        append(UInt8((v >> 8) & 0xFF))
        append(UInt8((v >> 16) & 0xFF))
        append(UInt8((v >> 24) & 0xFF))
    }
}

private func readExact(_ fh: FileHandle, _ n: Int) -> Data? {
    var out = Data()
    out.reserveCapacity(n)
    while out.count < n {
        let chunk = fh.readData(ofLength: n - out.count)
        if chunk.isEmpty { return nil }
        out.append(chunk)
    }
    return out
}

final class Bridge: NSObject, ICDeviceBrowserDelegate, ICCameraDeviceDelegate {
    private let browser = ICDeviceBrowser()
    private let filter: String
    private let timeoutSec: Double
    private var cam: ICCameraDevice?
    private var ready = false
    private var closing = false
    private var txid: UInt32 = 1

    init(filter: String, timeoutSec: Double) {
        self.filter = filter.lowercased()
        self.timeoutSec = timeoutSec
        super.init()
        browser.delegate = self
        browser.browsedDeviceTypeMask = ICDeviceTypeMask(
            rawValue: ICDeviceTypeMask.camera.rawValue | ICDeviceLocationTypeMask.local.rawValue
        )!
    }

    func start() {
        browser.start()
        // timeout runs on main queue so `ready`/`closing` stay main-thread only
        DispatchQueue.main.asyncAfter(deadline: .now() + timeoutSec) {
            if !self.ready && !self.closing {
                fail(2, "timed out waiting for SIGMA Merrill PTP camera (check USB Mode = PTP & cable)")
            }
        }
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didAdd device: ICDevice, moreComing: Bool) {
        guard cam == nil, let c = device as? ICCameraDevice else { return }
        let name = (c.name ?? "").lowercased()
        let matches = !filter.isEmpty
            ? name.contains(filter)
            : ["sigma", "dp1", "dp2", "dp3", "eos 5d"].contains(where: name.contains)
        guard matches else { return }
        cam = c
        c.delegate = self
        c.requestOpenSession()
    }

    func device(_ device: ICDevice, didOpenSessionWithError error: Error?) {
        if let e = error { fail(3, "open session failed: \(e.localizedDescription)") }
    }

    func device(_ device: ICDevice, didCloseSessionWithError error: Error?) {
        closing = true
        exit(0)
    }

    func didRemove(_ device: ICDevice) {
        exit(closing ? 0 : 4)
    }

    func deviceDidBecomeReady(_ device: ICDevice) {
        guard !ready, let c = cam else { return }
        ready = true
        let nameData = (c.name ?? "SIGMA").data(using: .utf8) ?? Data()
        var hello = Data()
        hello.putU16(UInt16(nameData.count))
        hello.append(nameData)
        FileHandle.standardOutput.write(hello)

        DispatchQueue.global(qos: .userInitiated).async {
            self.serveLoop(c)
        }
    }

    // required no-op delegate stubs
    func deviceBrowser(_ browser: ICDeviceBrowser, didRemove device: ICDevice, moreGoing: Bool) {}
    func cameraDevice(_ camera: ICCameraDevice, didAdd items: [ICCameraItem]) {}
    func cameraDevice(_ camera: ICCameraDevice, didRemove items: [ICCameraItem]) {}
    func cameraDevice(_ camera: ICCameraDevice, didRenameItems items: [ICCameraItem]) {}
    func cameraDeviceDidChangeCapability(_ camera: ICCameraDevice) {}
    func cameraDevice(_ camera: ICCameraDevice, didReceiveThumbnail thumbnail: CGImage?, for item: ICCameraItem, error: Error?) {}
    func cameraDevice(_ camera: ICCameraDevice, didReceiveMetadata metadata: [AnyHashable: Any]?, for item: ICCameraItem, error: Error?) {}
    func cameraDevice(_ camera: ICCameraDevice, didReceivePTPEvent eventData: Data) {}
    func cameraDeviceDidRemoveAccessRestriction(_ device: ICDevice) {}
    func cameraDeviceDidEnableAccessRestriction(_ device: ICDevice) {}
    func deviceDidBecomeReady(withCompleteContentCatalog camera: ICCameraDevice) {}

    private func serveLoop(_ c: ICCameraDevice) {
        let stdin = FileHandle.standardInput
        let stdout = FileHandle.standardOutput
        while let hdr = readExact(stdin, 3) {
            let op = hdr.u16le(0)
            let np = Int(hdr[2])
            guard let pBytes = readExact(stdin, np * 4 + 4) else { break }

            var cmd = Data()
            cmd.putU32(UInt32(12 + np * 4))
            cmd.putU16(1) // Command Container
            cmd.putU16(op)
            cmd.putU32(txid)
            txid &+= 1
            if np > 0 { cmd.append(pBytes.subdata(in: 0..<(np * 4))) }

            let outLen = Int(pBytes.u32le(np * 4))
            var outData: Data?
            if outLen > 0 {
                guard let od = readExact(stdin, outLen) else { break }
                outData = od
            }

            let sem = DispatchSemaphore(value: 0)
            var respCode: UInt16 = 0
            var respParams = Data()
            var payload = Data()
            var errMsg: String?

            c.requestSendPTPCommand(cmd, outData: outData) { data, ptpResp, err in
                if let e = err { errMsg = e.localizedDescription }
                if ptpResp.count >= 12 {
                    respCode = ptpResp.u16le(6)
                    if ptpResp.count > 12 {
                        respParams = ptpResp.subdata(in: 12..<ptpResp.count)
                    }
                }
                payload = data
                sem.signal()
            }

            let waitSec: Double = switch op {
            case PtpOp.fwWrite: 60.0
            case PtpOp.eosTrigger: 900.0 // long exposures run up to 600 s before readout
            default: 15.0
            }
            if sem.wait(timeout: .now() + waitSec) == .timedOut {
                fail(5, "PTP opcode 0x\(String(op, radix: 16)) timed out")
            }
            if let m = errMsg, respCode == 0 {
                fail(6, "PTP opcode 0x\(String(op, radix: 16)): \(m)")
            }

            var reply = Data()
            reply.putU16(respCode)
            let nr = UInt8(min(respParams.count / 4, 5))
            reply.append(nr)
            if nr > 0 { reply.append(respParams.subdata(in: 0..<(Int(nr) * 4))) }
            reply.putU32(UInt32(payload.count))
            reply.append(payload)
            stdout.write(reply)
        }
        DispatchQueue.main.async {
            self.closing = true
            c.requestCloseSession()
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { exit(0) }
        }
    }
}

let args = CommandLine.arguments
let filter = args.count > 1 ? args[1] : ""
let timeout = args.count > 2 ? (Double(args[2]) ?? 5.0) : 5.0
let bridge = Bridge(filter: filter, timeoutSec: timeout)
bridge.start()
RunLoop.main.run()
