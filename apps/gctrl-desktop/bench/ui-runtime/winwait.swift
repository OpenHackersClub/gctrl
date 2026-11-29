// Print the epoch milliseconds at which process <pid> first has an on-screen,
// layer-0 window, polling every 2 ms. Exits 1 after <timeout_ms>.
//
// Usage: winwait <pid> <timeout_ms>
// Window owner PIDs are readable without the Screen Recording permission.
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count == 3, let pid = Int32(args[1]), let timeout = Double(args[2]) else {
    FileHandle.standardError.write("usage: winwait <pid> <timeout_ms>\n".data(using: .utf8)!)
    exit(2)
}

let deadline = Date().addingTimeInterval(timeout / 1000)
while Date() < deadline {
    if let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] {
        for w in list {
            let owner = (w[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value
            let layer = (w[kCGWindowLayer as String] as? NSNumber)?.intValue
            if owner == pid && layer == 0 {
                print(Int64(Date().timeIntervalSince1970 * 1000))
                exit(0)
            }
        }
    }
    usleep(2000)
}
exit(1)
