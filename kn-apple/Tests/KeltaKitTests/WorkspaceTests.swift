import Testing
@testable import KeltaKit

/// Spec p8/02 R57: `parseBaseUrl`'s rule (`@kn/sdk` `http/destination.ts`).
struct WorkspaceTests {
    @Test func acceptsAWorkspaceURL() throws {
        let ws = try WorkspaceURL.parse("https://Kelta.Example/acme")
        #expect(ws.origin.description == "https://kelta.example")
        #expect(ws.slug == "acme")
        #expect(ws.description == "https://kelta.example/acme")
        #expect(try WorkspaceURL.parse("https://kelta.example:8443/acme-2").origin.description == "https://kelta.example:8443")
    }

    @Test(arguments: [
        "http://kelta.example/acme",            // not https
        "https://user:pw@kelta.example/acme",   // userinfo
        "https://user@kelta.example/acme",
        "https://kelta.example/acme?x=1",       // a query
        "https://kelta.example/acme#top",       // a fragment
        "https://kelta.example/acme/records",   // two segments
        "https://kelta.example/acme/",          // a trailing slash
        "https://kelta.example",                // no slug
        "https://kelta.example/",
        "https://kelta.example//acme",          // an empty segment
        "https://kelta.example/%2e%2e",         // a dot segment
        "https://kelta.example/Acme",           // not a slug
        "https://kelta.example/ab",             // too short
        "https://kelta.example/acme-",          // ends with a hyphen
        "https://kelta.example/ac me",          // whitespace
        "https://kelta.example\\acme",          // a backslash
        "ftp://kelta.example/acme",
        "kelta.example/acme",
    ])
    func refuses(_ text: String) {
        #expect(throws: WorkspaceURLError.invalid) { try WorkspaceURL.parse(text, allowLoopbackHTTP: true) }
    }

    @Test func loopbackHttpOnlyWhereAllowed() throws {
        #expect(throws: WorkspaceURLError.invalid) { try WorkspaceURL.parse("http://localhost:8080/acme", allowLoopbackHTTP: false) }
        #expect(try WorkspaceURL.parse("http://localhost:8080/acme", allowLoopbackHTTP: true).origin.description == "http://localhost:8080")
        #expect(try WorkspaceURL.parse("http://app.localhost/acme", allowLoopbackHTTP: true).slug == "acme")
        #expect(throws: WorkspaceURLError.invalid) { try WorkspaceURL.parse("http://localhost.example/acme", allowLoopbackHTTP: true) }
    }

    @Test func twoWorkspacesOnOneHostAreDistinct() throws {
        let a = try WorkspaceURL.parse("https://kelta.example/acme")
        let b = try WorkspaceURL.parse("https://kelta.example/globex")
        #expect(a != b)
        #expect(a.origin == b.origin)
    }
}
