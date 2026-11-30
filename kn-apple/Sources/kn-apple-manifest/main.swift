// `swift run kn-apple-manifest [--renderer apple|watch] [--check] [path]` (kn-dev spec p8/02 R15,
// W5): writes `catalog/renderer-apple.json` from `ComponentRegistry` and the menu action table, or
// `catalog/renderer-watch.json` from `WatchRegistry`; with `--check` it exits 1 when the committed
// file differs.
import Foundation
import KeltaKit

var arguments = Array(CommandLine.arguments.dropFirst())
var renderer = "apple"
if arguments.first == "--renderer", arguments.count > 1 {
    renderer = arguments[1]
    arguments.removeFirst(2)
}
let check = arguments.first == "--check"
if check { arguments.removeFirst() }
let manifest: RendererManifest
switch renderer {
case "apple": manifest = .apple
case "watch": manifest = .watch
default:
    FileHandle.standardError.write(Data("kn-apple-manifest: unknown renderer \(renderer) (apple or watch)\n".utf8))
    exit(2)
}
let path = arguments.first ?? "catalog/renderer-\(renderer).json"
let generated = manifest.canonicalJSON

if check {
    let committed = (try? String(contentsOfFile: path, encoding: .utf8)) ?? ""
    if committed != generated {
        FileHandle.standardError.write(Data("kn-apple-manifest: \(path) differs from the \(renderer) registry; run `swift run kn-apple-manifest --renderer \(renderer)` in kn-apple/ and commit it\n".utf8))
        exit(1)
    }
    print("kn-apple-manifest: \(path) equals the \(renderer) registry")
} else {
    do {
        try generated.write(toFile: path, atomically: true, encoding: .utf8)
        print("kn-apple-manifest: wrote \(path)")
    } catch {
        FileHandle.standardError.write(Data("kn-apple-manifest: cannot write \(path): \(error)\n".utf8))
        exit(1)
    }
}
