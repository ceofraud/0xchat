import AppKit
import SwiftUI

/// The bottom row: status chip + message field in one outlined well, Send beside it.
struct ComposerBar: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var focused = false
    @State private var hovered = false

    var body: some View {
        let snap = model.snap
        let session = model.activeSession
        let connected = session?.connected ?? false
        let budget = snap.composer.budget
        let rowH = max(32, typo.size + 18)
        ZStack(alignment: .bottom) {
            HStack(spacing: 8) {
                HStack(spacing: 0) {
                    StatusChip()
                    Rectangle().fill(pal.border).frame(width: 1, height: rowH - 8 - 8).padding(.leading, 4).padding(.trailing, 8)
                    ComposerField(text: $model.input, placeholder: hint(connected), pal: pal, typo: typo,
                                  focusToken: model.focusToken, focused: $focused, model: model)
                    if let b = budget { counter(b) }
                }
                .padding(.horizontal, 4)
                .frame(height: rowH)
                .background(RoundedRectangle(cornerRadius: radius).fill(pal.well))
                .overlay(RoundedRectangle(cornerRadius: radius)
                    .strokeBorder(focused && connected ? pal.accent : (hovered ? pal.borderStrong : pal.border),
                                  lineWidth: focused && connected ? 1.5 : 1))
                .onHover { hovered = $0 }
                if connected {
                    Button("Send") { model.submit() }
                        .buttonStyle(PrimaryButtonStyle()).frame(width: 72, height: rowH)
                } else {
                    Text("Send").foregroundColor(pal.muted)
                        .frame(width: 72, height: rowH)
                        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
                        .help("Connect to a network to send messages")
                }
            }
            .padding(.horizontal, 8).padding(.vertical, 4)
            .background(pal.bg)
            .overlay(alignment: .bottom) {
                if !snap.composer.cmdMatches.isEmpty {
                    CommandPopup().offset(y: -(rowH + 14)).frame(maxHeight: .infinity, alignment: .bottom)
                }
            }
        }
        .zIndex(1)
    }

    private func hint(_ connected: Bool) -> String {
        if !connected { return "Connect first — then /join #channel, /list, /msg nick hello…" }
        let d = model.snap.detail
        switch model.snap.active.k {
        case "channel": if let n = d.name { return "Message \(n) · / for commands" }
        case "private": if let n = d.nick { return "Message \(n) · / for commands" }
        default: break
        }
        return "/join #channel · /msg nick hello · / for commands"
    }

    private func counter(_ b: Budget) -> some View {
        var text = "\(b.used)/\(b.limit) B"
        var color = pal.muted
        var tip = "Bytes of the message line used"
        if b.lines > 1 {
            text += " · \(b.lines) lines"
            color = pal.danger
            tip = "Too long for one IRC line — it will be sent as \(b.lines) messages"
        } else if b.used * 10 >= b.limit * 9 {
            color = pal.warning
            tip = "Close to the IRC line limit"
        }
        return Text(text).font(typo.mono).foregroundColor(color).padding(.horizontal, 6).help(tip)
    }
}

/// The slash-command completion popup above the composer.
struct CommandPopup: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        let matches = model.snap.composer.cmdMatches
        let idx = model.snap.composer.cmdIndex
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(matches.prefix(10).enumerated()), id: \.offset) { i, c in
                HStack(spacing: 8) {
                    Text("/" + c.name).font(typo.mono).foregroundColor(pal.text)
                    Text(c.usage).font(typo.mono).foregroundColor(pal.muted)
                    Spacer(minLength: 12)
                    Text(c.help).font(typo.small).foregroundColor(pal.muted).lineLimit(1)
                }
                .padding(.horizontal, 8).padding(.vertical, 3)
                .background(i == idx ? pal.sel : .clear)
                .contentShape(Rectangle())
                .onTapGesture { model.cmdAccept(index: i) }
            }
        }
        .padding(4)
        .background(RoundedRectangle(cornerRadius: radius).fill(pal.raised))
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.borderStrong, lineWidth: 1))
        .padding(.horizontal, 12)
        .frame(maxWidth: 720)
    }
}

/// The chip at the left of the field: who you are on the active network and
/// how the link is doing; clicking opens its details (or connects, offline).
struct StatusChip: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var open = false
    @State private var pulse = false

    var body: some View {
        let s = model.activeSession
        let offline = !(s?.registered ?? false) && !(s?.connecting ?? false) && !(s?.connected ?? false) && !(s?.reconnecting ?? false)
        let connecting = !(s?.registered ?? false) && !offline
        Hover { hovered in
            HStack(spacing: 6) {
                dot(offline: offline, connecting: connecting, slow: (s?.lagMs ?? 0) > 1000)
                if offline {
                    Text("offline").foregroundColor(pal.muted)
                    Text("·").foregroundColor(pal.muted)
                    Text("Connect").foregroundColor(pal.accent)
                } else if connecting {
                    Text("connecting…").foregroundColor(pal.muted)
                } else if let s {
                    Text(s.nick).foregroundColor(pal.text).lineLimit(1)
                    if !s.modes.isEmpty { Text(s.modes).foregroundColor(pal.muted) }
                    if s.away { Text("away").foregroundColor(pal.muted) }
                }
                if !offline {
                    Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).foregroundColor(pal.muted)
                }
            }
            .font(typo.body)
            .padding(.leading, 10).padding(.trailing, 8)
            .frame(minHeight: 24)
            .background(RoundedRectangle(cornerRadius: radius).fill(hovered ? pal.raised : .clear))
            .contentShape(Rectangle())
            .onTapGesture {
                if offline { connectAction() } else { open.toggle() }
            }
            .help(offline ? tip() : "Status menu")
            .popover(isPresented: $open, arrowEdge: .top) { popover }
        }
        .onAppear { withAnimation(.easeInOut(duration: 0.6).repeatForever(autoreverses: true)) { pulse = true } }
    }

    @ViewBuilder private func dot(offline: Bool, connecting: Bool, slow: Bool) -> some View {
        if offline {
            Circle().strokeBorder(pal.muted, lineWidth: 1.3).frame(width: 8, height: 8)
        } else if connecting {
            Circle().fill(pal.warning).frame(width: 8, height: 8).opacity(pulse ? 1 : 0.55)
        } else {
            Circle().fill(slow ? pal.warning : pal.success).frame(width: 8, height: 8)
        }
    }

    private func tip() -> String {
        if model.snap.firstRun.restore > 0 { return "Restore last session's connections" }
        if let s = model.activeSession, !s.host.isEmpty { return "Reconnect to \(s.label)" }
        return "Choose a network to connect to"
    }

    private func connectAction() {
        if model.snap.firstRun.restore > 0 { model.menu("restore") }
        else if let s = model.activeSession, !s.host.isEmpty { model.reconnectNow(s.id) }
        else { model.menu("networks") }
    }

    @ViewBuilder private var popover: some View {
        if let s = model.activeSession {
            VStack(alignment: .leading, spacing: 4) {
                if s.registered {
                    HStack { Text(s.nick).font(typo.strong); if s.away { Caption("away") } }
                    Caption("\(s.label) · \(s.host):\(s.port) · \(s.tls ? "TLS" : "plain")")
                    if let l = s.lagMs { Caption("Lag \(l < 1000 ? "\(l)ms" : String(format: "%.1fs", Double(l) / 1000))") }
                    if s.tlsUnverified { Text("Certificate not verified").font(typo.small).foregroundColor(pal.warning) }
                } else {
                    Text("Connecting to \(s.label)…")
                    Caption(s.status)
                }
                Hairline().padding(.vertical, 4)
                Button {
                    open = false
                    model.disconnectSession(s.id)
                } label: {
                    Text(s.registered ? "Disconnect" : "Cancel connecting").foregroundColor(pal.danger)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.plain)
            }
            .padding(12).frame(minWidth: 200).background(pal.surface)
        }
    }
}

// MARK: - the text field

/// A single-line field that routes Tab / arrows / Enter / Escape to the
/// engine's completion, history and submit logic.
struct ComposerField: NSViewRepresentable {
    @Binding var text: String
    var placeholder: String
    var pal: Pal
    var typo: Typo
    var focusToken: Int
    @Binding var focused: Bool
    var model: AppModel

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSTextField {
        let f = NSTextField()
        f.isBordered = false
        f.drawsBackground = false
        f.focusRingType = .none
        f.delegate = context.coordinator
        f.lineBreakMode = .byClipping
        f.cell?.usesSingleLineMode = true
        f.cell?.isScrollable = true
        f.setContentHuggingPriority(.defaultLow, for: .horizontal)
        f.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        context.coordinator.field = f
        DispatchQueue.main.async { f.window?.makeFirstResponder(f) }
        return f
    }

    func updateNSView(_ f: NSTextField, context: Context) {
        let c = context.coordinator
        c.parent = self
        if f.stringValue != text { f.stringValue = text }
        f.font = typo.family.flatMap { NSFont(name: $0, size: typo.size) } ?? NSFont.systemFont(ofSize: typo.size)
        f.textColor = pal.nsText
        f.placeholderAttributedString = NSAttributedString(
            string: placeholder, attributes: [.foregroundColor: pal.nsMuted, .font: f.font!])
        if let editor = f.currentEditor() as? NSTextView { editor.insertionPointColor = pal.nsText }
        if c.lastFocusToken != focusToken {
            c.lastFocusToken = focusToken
            DispatchQueue.main.async {
                f.window?.makeFirstResponder(f)
                if let e = f.currentEditor() { e.selectedRange = NSRange(location: (f.stringValue as NSString).length, length: 0) }
            }
        }
    }

    @MainActor
    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: ComposerField
        weak var field: NSTextField?
        var lastFocusToken = 0
        init(_ p: ComposerField) { parent = p }

        func controlTextDidBeginEditing(_ obj: Notification) { parent.focused = true }
        func controlTextDidEndEditing(_ obj: Notification) { parent.focused = false }

        func controlTextDidChange(_ obj: Notification) {
            guard let f = obj.object as? NSTextField else { return }
            parent.text = f.stringValue
            parent.model.inputChanged(f.stringValue)
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            let model = parent.model
            let popup = !model.snap.composer.cmdMatches.isEmpty
            switch sel {
            case #selector(NSResponder.insertNewline(_:)):
                if popup {
                    model.cmdAccept()
                    model.submit()
                } else {
                    model.submit()
                }
                return true
            case #selector(NSResponder.insertTab(_:)):
                if popup { model.cmdAccept() } else { model.tabComplete(back: false) }
                return true
            case #selector(NSResponder.insertBacktab(_:)):
                if !popup { model.tabComplete(back: true) }
                return true
            case #selector(NSResponder.moveUp(_:)):
                if popup { model.cmdMove(back: true) } else { model.history("prev") }
                return true
            case #selector(NSResponder.moveDown(_:)):
                if popup { model.cmdMove(back: false) } else { model.history("next") }
                return true
            case #selector(NSResponder.cancelOperation(_:)):
                if popup { model.cmdDismiss() } else { model.history("cancel") }
                return true
            default:
                return false
            }
        }
    }
}

// MARK: - toasts

/// One floating toast per thing currently happening, above the composer.
struct ToastStack: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        VStack(spacing: 6) {
            ForEach(model.snap.toasts) { t in ToastView(toast: t) }
        }
        .padding(.horizontal, 12)
        .allowsHitTesting(!model.snap.toasts.isEmpty)
    }
}

struct ToastView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var toast: Toast

    var body: some View {
        let tint = color
        HStack(spacing: 8) {
            GlyphView(glyph: toast.tone == "info" ? .check : .cross, color: tint).frame(width: 16, height: 16)
            Text(toast.text).foregroundColor(pal.text).lineLimit(1)
            if let label = toast.actionLabel, let action = toast.action {
                Button(label) { perform(action) }.buttonStyle(GhostButtonStyle())
            }
            if toast.k == "reconnect", toast.waiting == true, let s = toast.session {
                Button("Retry now") { model.reconnectNow(s) }.buttonStyle(GhostButtonStyle())
            }
            if toast.k == "alert" || (toast.k == "notice" && toast.tone == "error") {
                Button {
                    if let n = toast.noticeId { model.dismissNotice(n) }
                    else if let s = toast.session { model.dismissAlert(s) }
                } label: { GlyphView(glyph: .cross, color: pal.muted).frame(width: 14, height: 14) }
                    .buttonStyle(.plain).help("Dismiss")
            }
        }
        .font(typo.body)
        .padding(.horizontal, 12).padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: radius).fill(pal.surface))
        .background(RoundedRectangle(cornerRadius: radius).fill(tint.opacity(0.12)))
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(tint.opacity(0.55), lineWidth: 1))
        .opacity(toast.opacity)
    }

    private var color: Color {
        switch toast.tone {
        case "error": return pal.danger
        case "warning": return pal.warning
        default: return pal.success
        }
    }

    private func perform(_ action: String) {
        switch action {
        case "identity": model.menu("identity")
        case "reconnect": if let s = toast.session { model.reconnectNow(s) }
        case "nickserv": if let s = toast.session { model.nickservOpen(s) }
        default: break
        }
    }
}
