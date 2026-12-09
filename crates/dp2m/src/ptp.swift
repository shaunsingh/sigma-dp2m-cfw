import Foundation
import ImageCaptureCore

func readExact(_ fh: FileHandle, _ n: Int) -> Data? {
    var out = Data()
    out.reserveCapacity(n)
    while out.count < n {
        let chunk = fh.readData(ofLength: n - out.count)
        if chunk.isEmpty { return nil }
        out.append(chunk)
    }
    return out
}

func u16le(_ d: Data, _ o: Int) -> UInt16 {
    UInt16(d[o]) | (UInt16(d[o + 1]) << 8)
}

func u32le(_ d: Data, _ o: Int) -> UInt32 {
    UInt32(d[o]) | (UInt32(d[o + 1]) << 8) | (UInt32(d[o + 2]) << 16) | (UInt32(d[o + 3]) << 24)
}

func putU16(_ d: inout Data, _ v: UInt16) {
    d.append(UInt8(v & 0xFF))
    d.append(UInt8((v >> 8) & 0xFF))
}

func putU32(_ d: inout Data, _ v: UInt32) {
    d.append(UInt8(v & 0xFF))
    d.append(UInt8((v >> 8) & 0xFF))
    d.append(UInt8((v >> 16) & 0xFF))
    d.append(UInt8((v >> 24) & 0xFF))
}

class Bridge: NSObject, ICDeviceBrowserDelegate, ICCameraDeviceDelegate {
    let browser = ICDeviceBrowser()
    let filter: String
    let timeoutSec: Double
    var cam: ICCameraDevice?
    var ready = false
    var closing = false
    var txid: UInt32 = 1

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
        // run timeout on main queue so ready is accessed exclusively on main thread (no data race)
        DispatchQueue.main.asyncAfter(deadline: .now() + timeoutSec) {
            if !self.ready && !self.closing {
                fputs("error: timed out waiting for SIGMA Merrill PTP camera (check USB Mode = PTP & cable)\n", stderr)
                exit(2)
            }
        }
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didAdd device: ICDevice, moreComing: Bool) {
        guard cam == nil, let c = device as? ICCameraDevice else { return }
        let name = (c.name ?? "").lowercased()
        if !filter.isEmpty {
            if !name.contains(filter) { return }
        } else if !(name.contains("sigma") || name.contains("dp1") || name.contains("dp2") || name.contains("dp3") || name.contains("eos 5d")) {
            return
        }
        cam = c
        c.delegate = self
        c.requestOpenSession()
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didRemove device: ICDevice, moreGoing: Bool) {}
    func device(_ device: ICDevice, didOpenSessionWithError error: Error?) {
        if let e = error {
            fputs("error: open session failed: \(e.localizedDescription)\n", stderr)
            exit(3)
        }
    }
    func device(_ device: ICDevice, didCloseSessionWithError error: Error?) {
        closing = true
        exit(0)
    }
    func didRemove(_ device: ICDevice) {
        exit(closing ? 0 : 4)
    }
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

    func deviceDidBecomeReady(_ device: ICDevice) {
        guard !ready, let c = cam else { return }
        ready = true
        let nameData = (c.name ?? "SIGMA").data(using: .utf8) ?? Data()
        var hello = Data()
        putU16(&hello, UInt16(nameData.count))
        hello.append(nameData)
        FileHandle.standardOutput.write(hello)

        DispatchQueue.global(qos: .userInitiated).async {
            self.serveLoop(c)
        }
    }

    func serveLoop(_ c: ICCameraDevice) {
        let stdin = FileHandle.standardInput
        let stdout = FileHandle.standardOutput
        while let hdr = readExact(stdin, 3) {
            let op = u16le(hdr, 0)
            let np = Int(hdr[2])
            guard let pBytes = readExact(stdin, np * 4 + 4) else { break }
            var cmd = Data()
            putU32(&cmd, UInt32(12 + np * 4))
            putU16(&cmd, 1) // Command Container
            putU16(&cmd, op)
            putU32(&cmd, txid)
            txid &+= 1
            if np > 0 { cmd.append(pBytes.subdata(in: 0..<(np * 4))) }
            let outLen = Int(u32le(pBytes, np * 4))
            var outData: Data? = nil
            if outLen > 0 {
                guard let od = readExact(stdin, outLen) else { break }
                outData = od
            }

            let sem = DispatchSemaphore(value: 0)
            var respCode: UInt16 = 0
            var respParams = Data()
            var payload = Data()
            var errMsg: String? = nil

            c.requestSendPTPCommand(cmd, outData: outData) { (data: Data, ptpResp: Data, err: Error?) in
                if let e = err {
                    errMsg = e.localizedDescription
                }
                if ptpResp.count >= 12 {
                    respCode = u16le(ptpResp, 6)
                    if ptpResp.count > 12 {
                        respParams = ptpResp.subdata(in: 12..<ptpResp.count)
                    }
                }
                payload = data
                sem.signal()
            }
            let waitSec: Double
            if op == 0x9505 {
                waitSec = 60.0
            } else if op == 0x910F {
                waitSec = 900.0 // long exposures can run to 600 s before readout
            } else {
                waitSec = 15.0
            }
            if sem.wait(timeout: .now() + waitSec) == .timedOut {
                fputs("error: PTP opcode 0x\(String(op, radix: 16)) timed out\n", stderr)
                exit(5)
            }
            if let m = errMsg, respCode == 0 {
                fputs("error: PTP opcode 0x\(String(op, radix: 16)): \(m)\n", stderr)
                exit(6)
            }
            var reply = Data()
            putU16(&reply, respCode)
            let nr = UInt8(min(respParams.count / 4, 5))
            reply.append(nr)
            if nr > 0 { reply.append(respParams.subdata(in: 0..<(Int(nr) * 4))) }
            putU32(&reply, UInt32(payload.count))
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
