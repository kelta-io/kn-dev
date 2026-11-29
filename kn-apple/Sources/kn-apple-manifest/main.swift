// `swift run kn-apple-manifest [--check] [path]` (kn-dev spec p8/02 R15): writes
// `catalog/renderer-apple.json` from `ComponentRegistry` and the menu action table, or with
// `--check` exits 1 when the committed file differs.
import Foundation
import KeltaKit

var arguments = Array(CommandLine.arguments.dropFirst())
let check = arguments.first == "--check"
if check { arguments.removeFirst() }
let path = arguments.first ?? "catalog/renderer-apple.json"
let generated = RendererManifest.apple.canonicalJSON

if check {
    let committed = (try? String(contentsOfFile: path, encoding: .utf8)) ?? ""
    if committed != generated {
        FileHandle.standardError.write(Data("kn-apple-manifest: \(path) differs from ComponentRegistry; run `swift run kn-apple-manifest` in kn-apple/ and commit it\n".utf8))
        exit(1)
    }
    print("kn-apple-manifest: \(path) equals the registry")
} else {
    do {
        try generated.write(toFile: path, atomically: true, encoding: .utf8)
        print("kn-apple-manifest: wrote \(path)")
    } catch {
        FileHandle.standardError.write(Data("kn-apple-manifest: cannot write \(path): \(error)\n".utf8))
        exit(1)
    }
}
