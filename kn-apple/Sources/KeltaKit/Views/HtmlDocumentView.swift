// `kn.html-document`, the app's one WebView (kn-dev spec p8/02 R46, R63; p4/16 Q1, G8; a
// security path). The core gives the frame's whole document (the server's sanitized markup under
// its own CSP, remote images parked until the reader asks). It loads into a `WKWebView` that can
// do nothing: JavaScript off, a non-persistent data store, `loadHTMLString` with no base URL, and
// a content rule list that blocks every load but `data:` images (and `https:` images once the
// reader chose Load images). A link never navigates the view: it opens through `openExternal`
// after R28's `href` rule. This is the only file in KeltaKit that may import WebKit.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI
import WebKit

struct HtmlDocumentNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        let testId = "\(node.testId)-document"
        let blocked = Int(model["blockedImages"]?.number ?? 0)
        let loaded = model["imagesLoaded"]?.bool == true
        VStack(alignment: .leading, spacing: 8) {
            if blocked > 0 && !loaded {
                HStack {
                    Image(systemName: "photo").accessibilityHidden(true)
                    VStack(alignment: .leading) {
                        Text(session.copy.plural("blocks.htmlDocument.remoteImages", count: String(blocked)))
                        Text(session.copy.text("blocks.htmlDocument.remoteImagesWarning")).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(session.copy.text("blocks.htmlDocument.loadImages")) { session.dispatch(node.id, "loadImages") }
                        .accessibilityIdentifier("\(testId)-load-images")
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("\(testId)-remote-images")
            }
            SandboxedDocument(html: model["document"]?.string ?? "", images: loaded, openHref: session.openHref)
                .frame(height: CGFloat(model["height"]?.number ?? 480))
                .accessibilityLabel(node.props["title"]?.string ?? session.copy.text("blocks.htmlDocument.frameTitle"))
                .accessibilityIdentifier("\(testId)-frame")
        }
    }
}

/// The content rules: block everything, then let `data:` images (and `https:` images) through.
enum DocumentRules {
    static func json(images: Bool) -> String {
        var rules = [
            #"{"trigger":{"url-filter":".*"},"action":{"type":"block"}}"#,
            #"{"trigger":{"url-filter":"^data:","resource-type":["image"]},"action":{"type":"ignore-previous-rules"}}"#,
        ]
        if images {
            rules.append(#"{"trigger":{"url-filter":"^https://","resource-type":["image"]},"action":{"type":"ignore-previous-rules"}}"#)
        }
        return "[" + rules.joined(separator: ",") + "]"
    }

    /// The configuration every document view starts from (R46).
    @MainActor
    static func configuration() -> WKWebViewConfiguration {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        configuration.preferences.isFraudulentWebsiteWarningEnabled = false
        return configuration
    }
}

/// What a test reads of the configuration and the rules, without importing WebKit (R63).
enum DocumentChecks {
    @MainActor
    static var javaScriptOff: Bool { !DocumentRules.configuration().defaultWebpagePreferences.allowsContentJavaScript }
    @MainActor
    static var persistent: Bool { DocumentRules.configuration().websiteDataStore.isPersistent }
    @MainActor
    static var opensWindows: Bool { DocumentRules.configuration().preferences.javaScriptCanOpenWindowsAutomatically }

    /// The rule list compiles for WebKit.
    @MainActor
    static func compiles(images: Bool) async -> Bool {
        let list = try? await WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "kn.html-document.check.\(images)", encodedContentRuleList: DocumentRules.json(images: images)
        )
        return list != nil
    }
}

/// Holds the web view's state: the rules in force and the document loaded under them.
@MainActor
final class DocumentCoordinator: NSObject, WKNavigationDelegate {
    var openHref: (String) -> Void = { _ in }
    private var loaded: (html: String, images: Bool)?
    private var rules: [Bool: WKContentRuleList] = [:]

    func show(_ html: String, images: Bool, in view: WKWebView) {
        if let loaded, loaded.html == html, loaded.images == images { return }
        loaded = (html, images)
        Task { [weak self, weak view] in
            guard let self, let view, let list = await self.ruleList(images: images) else { return }
            // Nothing loads before its rules are in place.
            view.configuration.userContentController.removeAllContentRuleLists()
            view.configuration.userContentController.add(list)
            guard self.loaded?.html == html, self.loaded?.images == images else { return }
            view.loadHTMLString(html, baseURL: nil)
        }
    }

    private func ruleList(images: Bool) async -> WKContentRuleList? {
        if let list = rules[images] { return list }
        let list = try? await WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: images ? "kn.html-document.images" : "kn.html-document.blocked",
            encodedContentRuleList: DocumentRules.json(images: images)
        )
        rules[images] = list
        return list
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        // The document itself is the one load (`about:blank` with the string); every other
        // navigation is cancelled, and a followed link opens outside after R28's rule.
        if action.navigationType == .other, action.request.url?.absoluteString == "about:blank" { return .allow }
        if action.navigationType == .linkActivated, let href = action.request.url?.absoluteString, RichText.allowed(href) != nil {
            openHref(href)
        }
        return .cancel
    }
}

#if os(macOS)
struct SandboxedDocument: NSViewRepresentable {
    let html: String
    let images: Bool
    let openHref: @MainActor (String) -> Void

    func makeCoordinator() -> DocumentCoordinator { DocumentCoordinator() }

    func makeNSView(context: Context) -> WKWebView {
        let view = WKWebView(frame: .zero, configuration: DocumentRules.configuration())
        view.navigationDelegate = context.coordinator
        view.allowsBackForwardNavigationGestures = false
        view.allowsMagnification = false
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.openHref = openHref
        context.coordinator.show(html, images: images, in: view)
    }
}
#else
struct SandboxedDocument: UIViewRepresentable {
    let html: String
    let images: Bool
    let openHref: @MainActor (String) -> Void

    func makeCoordinator() -> DocumentCoordinator { DocumentCoordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let view = WKWebView(frame: .zero, configuration: DocumentRules.configuration())
        view.navigationDelegate = context.coordinator
        view.allowsBackForwardNavigationGestures = false
        view.allowsLinkPreview = false
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.openHref = openHref
        context.coordinator.show(html, images: images, in: view)
    }
}
#endif
#endif
