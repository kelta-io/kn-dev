// The parts of a report a model has a hand in (kn-dev spec p11/03): the question (`kn.report-ask` in
// the library, and the same input on a report's page and a draft's, R40, R43), a draft's conversation
// (R41), the summary of the figures (R36) and what a figure's change is made of (R43). The core keeps
// what is typed, sends it, polls, and writes and formats every text; this draws it and sends the
// events back.
#if !os(watchOS)
import SwiftUI

/// The library's question, or the one line on what is still to set; nothing for anyone else.
struct ReportAskNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        if let ask = node.model?["ask"], ask.object != nil {
            ReportAsk(ask: ask) { session.dispatch(node.id, $0, $1) }
        } else if let setup = node.model?["setup"]?.string {
            Text(setup)
                .font(.subheadline)
                .foregroundStyle(ThemeColor(.mutedFg))
                .accessibilityIdentifier("kn-report-ask-setup")
        }
    }
}

struct ReportAsk: View {
    let ask: JSONValue
    let send: ReportSend
    /// A draft's conversation puts the reader here after Change.
    var focus: FocusState<Bool>.Binding?

    var body: some View {
        let label = ask["label"]?.string ?? ""
        let status = ask["status"]?.string
        let limit = Int(ask["maxLength"]?.number ?? 2000)
        VStack(alignment: .leading, spacing: 8) {
            LabeledField(
                label: label, help: (ask["note"]?.array ?? []).compactMap(\.string).joined(separator: " "),
                error: ask["error"]?.string, testId: "kn-report-ask"
            ) {
                field(label, limit: limit) { if status == "ready" { send("ask", nil) } }
            }
            HStack {
                Spacer()
                Button { if status == "ready" { send("ask", nil) } } label: {
                    HStack(spacing: 6) {
                        if status == "sending" { ProgressView().controlSize(.small).accessibilityHidden(true) }
                        Text(ask["submit"]?.string ?? "")
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(status == "waiting")
                .accessibilityIdentifier("kn-report-ask-submit")
            }
        }
        .padding(12)
        .background(ThemeColor(.surface), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-report-ask")
    }

    @ViewBuilder
    private func field(_ label: String, limit: Int, submit: @escaping () -> Void) -> some View {
        let input = TextField("", text: Binding(
            get: { ask["value"]?.string ?? "" },
            set: {
                // A field writes its own text back when it takes the focus: that is no edit, and would
                // undo the phrase Change has just put here.
                let text = String($0.prefix(limit))
                if text != ask["value"]?.string ?? "" { send("question", ["value": .string(text)]) }
            }
        ), axis: .vertical)
            .lineLimit(2 ... 6)
            .textFieldStyle(.roundedBorder)
            .submitLabel(.send)
            .onSubmit(submit)
            .accessibilityLabel(label)
            .accessibilityIdentifier("kn-report-ask-input")
        if let focus { input.focused(focus) } else { input }
    }
}

/// One turn of a conversation about a draft report: every question is a draft of its own.
struct ReportDraft: View {
    let draft: JSONValue
    let ask: JSONValue
    let send: ReportSend
    @FocusState private var typing: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            questions
            if let progress = draft["progress"]?.string {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                    Text(progress).font(.subheadline).accessibilityIdentifier("kn-report-draft-progress")
                    Spacer()
                    if let stop = draft["stop"]?.string {
                        Button(stop) { send("stop", nil) }.buttonStyle(.bordered).accessibilityIdentifier("kn-report-draft-stop")
                    }
                }
            }
            if let message = draft["message"], message.object != nil {
                Text(message["text"]?.string ?? "")
                    .font(.subheadline)
                    .foregroundStyle(ThemeColor(message["tone"]?.string == "danger" ? .danger : .fg))
                    .accessibilityIdentifier("kn-report-draft-message")
            }
            answers
            if let reading = draft["reading"], reading.object != nil { read(reading) }
            if let assumed = draft["assumptions"], assumed.object != nil {
                VStack(alignment: .leading, spacing: 4) {
                    heading(assumed["title"])
                    ForEach(Array((assumed["items"]?.array ?? []).enumerated()), id: \.offset) { _, item in
                        Text(item.string ?? "").font(.subheadline)
                    }
                }
            }
            if let personal = draft["personal"]?.string {
                Text(personal).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
            }
            if let more = draft["suggestions"], more.object != nil {
                VStack(alignment: .leading, spacing: 8) {
                    heading(more["title"])
                    ForEach(Array((more["items"]?.array ?? []).enumerated()), id: \.offset) { at, item in
                        Button(item.string ?? "") { send("suggest", ["index": .number(Double(at))]) }
                            .buttonStyle(.bordered)
                            .accessibilityIdentifier("kn-report-suggestion")
                    }
                }
            }
            if ask.object != nil { ReportAsk(ask: ask, send: send, focus: $typing) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(draft["label"]?.string ?? "")
        .accessibilityIdentifier("kn-report-draft")
    }

    /// The questions before this one, then this one.
    @ViewBuilder
    private var questions: some View {
        ForEach(Array((draft["earlier"]?.array ?? []).enumerated()), id: \.offset) { _, question in
            Text(question.string ?? "").font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
        }
        if let question = draft["question"]?.string {
            Text(question)
                .font(.subheadline)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(ThemeColor(.accent), in: RoundedRectangle(cornerRadius: 8))
                .accessibilityIdentifier("kn-report-draft-question")
        }
    }

    /// What the model asks back, with its answers as buttons.
    private var answers: some View {
        ForEach(Array((draft["questions"]?.array ?? []).enumerated()), id: \.offset) { at, question in
            VStack(alignment: .leading, spacing: 8) {
                Text(question["question"]?.string ?? "").font(.subheadline)
                ForEach(Array((question["answers"]?.array ?? []).enumerated()), id: \.offset) { index, answer in
                    let chosen = answer["chosen"]?.bool == true
                    Button { send("answer", ["question": .number(Double(at)), "answer": .number(Double(index))]) } label: {
                        HStack(spacing: 6) {
                            if chosen { Image(systemName: "checkmark").accessibilityHidden(true) }
                            Text(answer["text"]?.string ?? "")
                        }
                    }
                    .buttonStyle(.bordered)
                    .accessibilityAddTraits(chosen ? .isSelected : [])
                    .accessibilityIdentifier("kn-report-answer")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(question["question"]?.string ?? "")
        }
    }

    /// What the report does, read from its definition and not from the model.
    private func read(_ reading: JSONValue) -> some View {
        let change = reading["change"]?.string ?? ""
        return VStack(alignment: .leading, spacing: 12) {
            heading(reading["title"])
            ForEach(Array((reading["datasets"]?.array ?? []).enumerated()), id: \.offset) { at, dataset in
                VStack(alignment: .leading, spacing: 4) {
                    Text(dataset["title"]?.string ?? "").font(.caption).foregroundStyle(ThemeColor(.mutedFg))
                    ForEach(Array((dataset["rows"]?.array ?? []).enumerated()), id: \.offset) { index, row in
                        let label = row["label"]?.string ?? ""
                        let text = row["text"]?.string ?? ""
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            (Text(label).foregroundStyle(ThemeColor(.mutedFg)) + Text(verbatim: " \(text)"))
                                .font(.subheadline)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            Button(change) {
                                send("change", ["dataset": .number(Double(at)), "row": .number(Double(index))])
                                typing = true
                            }
                            .buttonStyle(.borderless)
                            .accessibilityLabel("\(change): \(label) \(text)")
                            .accessibilityIdentifier("kn-report-change")
                        }
                    }
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-report-reading")
    }

    private func heading(_ text: JSONValue?) -> some View {
        Text(text?.string ?? "").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
    }
}

/// The summary of the figures on the page, always with who wrote it (R36); or the button that asks
/// for one.
struct ReportSummary: View {
    let summary: JSONValue
    let send: ReportSend

    var body: some View {
        if let offer = summary["offer"]?.string {
            Button { send("summarize", nil) } label: {
                HStack(spacing: 6) {
                    IconView(name: "sparkles", size: 15)
                    Text(offer)
                }
            }
            .buttonStyle(.bordered)
            .accessibilityIdentifier("kn-report-summarize")
        } else {
            VStack(alignment: .leading, spacing: 8) {
                Text(summary["title"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                if let writing = summary["writing"]?.string {
                    Text(writing).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                }
                if let text = summary["text"]?.string {
                    Text(spoken(text, in: summary["language"]?.string))
                        .font(.subheadline)
                        .textSelection(.enabled)
                        .accessibilityIdentifier("kn-report-summary-text")
                }
                if let label = summary["label"]?.string {
                    Text([label, summary["partial"]?.string].compactMap(\.self).joined(separator: " "))
                        .font(.caption)
                        .foregroundStyle(ThemeColor(.mutedFg))
                        .accessibilityIdentifier("kn-report-summary-label")
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(ThemeColor(.surface), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border)))
            .accessibilityElement(children: .contain)
            .accessibilityLabel(summary["title"]?.string ?? "")
            .accessibilityIdentifier("kn-report-summary")
        }
    }

    /// The text with its language, so VoiceOver reads it in the right voice.
    private func spoken(_ text: String, in language: String?) -> AttributedString {
        var out = AttributedString(text)
        out.languageIdentifier = language
        return out
    }
}

/// What a figure's change is made of, as bars and as the same figures in a table.
struct ReportChanged: View {
    let changed: JSONValue
    let send: ReportSend

    var body: some View {
        let status = changed["status"]?.string
        VStack(alignment: .leading, spacing: 12) {
            if status == "idle" || status == "loading" {
                HStack(spacing: 8) {
                    Button(changed["title"]?.string ?? "") { if status == "idle" { send("explain", nil) } }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("kn-report-changed-ask")
                    if status == "loading" {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                        Text(changed["busy"]?.string ?? "").font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    }
                }
            } else {
                Text(changed["title"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                total
                by
                let rows = changed["rows"]?.array ?? []
                if !rows.isEmpty {
                    bars(rows)
                    table(rows)
                }
                if let note = changed["note"]?.string {
                    Text(note).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg)).accessibilityIdentifier("kn-report-changed-note")
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-report-changed")
    }

    @ViewBuilder
    private var total: some View {
        if let total = changed["total"], total.object != nil {
            let headings = changed["headings"] ?? .null
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(headings["value"]?.string ?? "").foregroundStyle(ThemeColor(.mutedFg))
                Text(total["value"]?.string ?? "").fontWeight(.medium)
                Text(headings["previous"]?.string ?? "").foregroundStyle(ThemeColor(.mutedFg))
                Text(total["previous"]?.string ?? "")
                ChangeText(change: ["text": total["ratio"]?.string != nil ? total["ratio"]! : total["delta"] ?? .null, "tone": total["tone"] ?? .null])
            }
            .font(.subheadline)
            .monospacedDigit()
        }
    }

    @ViewBuilder
    private var by: some View {
        if let choice = changed["choice"], choice.object != nil {
            let label = choice["label"]?.string ?? ""
            LabeledField(label: label, testId: "kn-report-changed-choice") {
                Picker(label, selection: Binding(
                    get: { choice["value"]?.string ?? "" },
                    set: { send("explainBy", ["value": .string($0)]) }
                )) {
                    ForEach((choice["options"]?.array ?? []).compactMap(ChoiceOption.init)) { Text($0.label).tag($0.value) }
                }
                .labelsHidden()
                .accessibilityLabel(label)
                .accessibilityIdentifier("kn-report-changed-by")
            }
        }
    }

    /// The table under them holds the same names and figures.
    private func bars(_ rows: [JSONValue]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(rows, id: \.["key"]) { row in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(row["label"]?.string ?? "").lineLimit(1)
                        Spacer()
                        Text(row["delta"]?.string ?? "").monospacedDigit()
                    }
                    .font(.subheadline)
                    GeometryReader { space in
                        Capsule().fill(ThemeColor(.accent))
                        Capsule()
                            .fill(ThemeColor(Self.fill(row)))
                            .frame(width: space.size.width * (row["bar"]?.number ?? 0) / 100)
                    }
                    .frame(height: 8)
                }
            }
        }
        .accessibilityHidden(true)
    }

    static func fill(_ row: JSONValue) -> ColorToken {
        switch row["tone"]?.string {
        case "positive": .success
        case "negative": .danger
        default: .primary
        }
    }

    private func table(_ rows: [JSONValue]) -> some View {
        let headings = changed["headings"] ?? .null
        let share = headings["share"]?.string
        return ScrollView(.horizontal) {
            Grid(alignment: .trailing, horizontalSpacing: 16, verticalSpacing: 8) {
                GridRow {
                    Text(headings["group"]?.string ?? "").gridColumnAlignment(.leading)
                    Text(headings["value"]?.string ?? "")
                    Text(headings["previous"]?.string ?? "")
                    Text(headings["delta"]?.string ?? "")
                    if let share { Text(share) }
                }
                .font(.caption.weight(.medium))
                .foregroundStyle(ThemeColor(.mutedFg))
                .accessibilityAddTraits(.isHeader)
                ForEach(rows, id: \.["key"]) { row in
                    Divider().gridCellUnsizedAxes(.horizontal)
                    GridRow {
                        Text(row["label"]?.string ?? "").accessibilityIdentifier("kn-report-changed-row")
                        Text(row["value"]?.string ?? "")
                        Text(row["previous"]?.string ?? "")
                        Text([row["delta"]?.string, row["ratio"]?.string.map { "(\($0))" }].compactMap(\.self).joined(separator: " "))
                        if share != nil { Text(row["share"]?.string ?? "") }
                    }
                    .monospacedDigit()
                }
            }
        }
    }
}
#endif
