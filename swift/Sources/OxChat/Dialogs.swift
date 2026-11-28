import AppKit
import SwiftUI

// MARK: - presenting

enum Dialog: Identifiable, Equatable {
    case redownload, xdccJoin, rejoin(UInt64), nickserv, about, identity, networks, prefs
    var id: String {
        switch self {
        case .redownload: return "redownload"
        case .xdccJoin: return "xdccJoin"
        case .rejoin(let s): return "rejoin\(s)"
        case .nickserv: return "nickserv"
        case .about: return "about"
        case .identity: return "identity"
        case .networks: return "networks"
        case .prefs: return "prefs"
        }
    }
}

/// Hosts every dialog as a sheet; the engine says which are open.
struct DialogsModifier: ViewModifier {
    @EnvironmentObject var model: AppModel
    @State private var presented: Dialog?

    private var current: Dialog? {
        let s = model.snap
        if s.pendingRedownload != nil { return .redownload }
        if s.pendingXdccJoin != nil { return .xdccJoin }
        if let r = s.rejoin.first { return .rejoin(r.session) }
        if s.nickservSetup != nil { return .nickserv }
        if s.modals.about { return .about }
        if s.modals.identity { return .identity }
        if s.modals.networks { return .networks }
        if s.modals.prefs { return .prefs }
        return nil
    }

    func body(content: Content) -> some View {
        // SwiftUI writes nil when a sheet goes away, including when the
        // engine swapped it for another (a rejoin prompt over Settings).
        // Only a sheet the engine still wants on screen was dismissed by
        // the user; closing anything else would drop a dialog it replaced.
        content.sheet(item: Binding(get: { current }, set: { new in
            if new == nil, let p = presented, p == current { dismiss(p) }
        })) { d in
            DialogHost(dialog: d)
                .onAppear { presented = d }
                .environmentObject(model)
                .environment(\.pal, Pal(model.snap.palette))
                .environment(\.typo, Typo(model.snap.prefs))
                .preferredColorScheme(model.snap.palette.dark ? .dark : .light)
        }
    }

    private func dismiss(_ d: Dialog) {
        switch d {
        case .redownload: model.confirmRedownload(false)
        case .xdccJoin: model.confirmXdccJoin(false)
        case .rejoin(let s): model.rejoinAnswer(session: s, rejoin: false)
        case .nickserv: model.nickservClose()
        case .about: model.closeModal("about")
        case .identity: model.closeModal("identity")
        case .networks: model.closeModal("networks")
        case .prefs: model.closeModal("prefs")
        }
    }
}

struct DialogHost: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var dialog: Dialog

    var body: some View {
        Group {
            switch dialog {
            case .redownload: RedownloadDialog()
            case .xdccJoin: XdccJoinDialog()
            case .rejoin(let s): RejoinDialogView(session: s)
            // a reopen from the menu over an open assistant starts afresh
            case .nickserv: NickServDialog().id(model.snap.nickservSetup?.opened ?? 0)
            case .about: AboutDialog()
            case .identity: IdentityDialog()
            case .networks: NetworksDialog()
            case .prefs: SettingsDialog()
            }
        }
        .background(pal.surface)
        .foregroundColor(pal.text)
    }
}

// MARK: - form pieces

struct Field: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @Binding var text: String
    var hint = ""
    var secure = false
    var width: CGFloat? = nil
    var enabled = true

    var body: some View {
        Group {
            if secure { SecureField(hint, text: $text) } else { TextField(hint, text: $text) }
        }
        .textFieldStyle(.plain)
        .font(typo.body)
        .padding(.horizontal, 8).padding(.vertical, 4)
        .frame(width: width)
        .background(RoundedRectangle(cornerRadius: radius).fill(pal.well))
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
        .opacity(enabled ? 1 : 0.5)
        .disabled(!enabled)
    }
}

struct FormRow<Content: View>: View {
    @Environment(\.pal) var pal
    var label: String
    @ViewBuilder var content: Content
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label).lineLimit(1).frame(width: 140, alignment: .leading)
            content
            Spacer(minLength: 0)
        }
    }
}

struct SaveCancelRow: View {
    var save: () -> Void
    var cancel: () -> Void
    var body: some View {
        HStack {
            Button("Save", action: save).buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
            Button("Cancel", action: cancel).buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Spacer()
        }
    }
}

struct CheckRow: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var title: String
    @Binding var isOn: Bool
    var enabled = true
    var body: some View {
        Button { isOn.toggle() } label: {
            HStack(spacing: 8) {
                ZStack {
                    RoundedRectangle(cornerRadius: 4).fill(isOn ? pal.accent : .clear)
                    RoundedRectangle(cornerRadius: 4).strokeBorder(isOn ? pal.accent : pal.borderStrong, lineWidth: 1)
                    if isOn { GlyphView(glyph: .check, color: pal.onAccent).frame(width: 14, height: 14) }
                }
                .frame(width: 16, height: 16)
                if !title.isEmpty { Text(title).font(typo.body).foregroundColor(pal.text) }
            }
        }
        .buttonStyle(.plain).disabled(!enabled).opacity(enabled ? 1 : 0.5)
    }
}

// MARK: - small dialogs

struct AboutDialog: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.typo) var typo
    var body: some View {
        VStack(spacing: 4) {
            if let url = resourceURL("logo", "png"), let img = NSImage(contentsOf: url) {
                Image(nsImage: img).resizable().interpolation(.high).frame(width: 64, height: 64).padding(.top, 16).padding(.bottom, 8)
            }
            Text("0xchat").font(.system(size: 28, weight: .semibold))
            Text(model.snap.version)
            Text("Build \(model.snap.build)").font(typo.small).opacity(0.6)
            Text("A minimal Internet Relay Chat client with a native macOS interface.")
                .multilineTextAlignment(.center).padding(.top, 6).padding(.horizontal, 24)
            Button("OK") { model.closeModal("about") }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.defaultAction).padding(.vertical, 14)
        }
        .frame(width: 380).padding(.bottom, 4)
    }
}

struct XdccJoinDialog: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var body: some View {
        let p = model.snap.pendingXdccJoin
        let channel = p?.channel ?? "", network = p?.network ?? ""
        let connected = p?.connected ?? true
        VStack(alignment: .leading, spacing: 12) {
            Text("Join channel?").font(.headline)
            Card {
                Text(connected
                     ? "You're not in \(channel) on \(network), so its bot won't take a request yet. Join \(channel)?"
                     : "\(network) isn't connected, so the bot in \(channel) can't be asked yet. Connect to \(network) and join \(channel)?")
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Button(connected ? "Join" : "Connect and Join") { model.confirmXdccJoin(true) }
                    .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
                Button("Cancel") { model.confirmXdccJoin(false) }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
                Spacer()
            }
        }
        .padding(16).frame(width: 380)
    }
}

struct RedownloadDialog: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Download again?").font(.headline)
            Card { Text("\"\(model.snap.pendingRedownload?.filename ?? "")\" is already in your download history. Download it again?")
                .frame(maxWidth: .infinity, alignment: .leading) }
            HStack {
                Button("Yes") { model.confirmRedownload(true) }.buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
                Button("No") { model.confirmRedownload(false) }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
                Spacer()
            }
        }
        .padding(16).frame(width: 380)
    }
}

struct RejoinDialogView: View {
    @EnvironmentObject var model: AppModel
    var session: UInt64
    var body: some View {
        let d = model.snap.rejoin.first { $0.session == session }
        VStack(alignment: .leading, spacing: 12) {
            Text("Rejoin channels on \(d?.label ?? "")").font(.headline)
            Card {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Select the channels to rejoin:")
                    ScrollView {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(Array((d?.choices ?? []).enumerated()), id: \.offset) { i, c in
                                CheckRow(title: c.name, isOn: Binding(get: { c.on },
                                                                      set: { model.rejoinSet(session: session, index: i, on: $0) }))
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 200)
                }
            }
            HStack {
                Button("Rejoin") { model.rejoinAnswer(session: session, rejoin: true) }
                    .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
                Button("Skip") { model.rejoinAnswer(session: session, rejoin: false) }
                    .buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
                Spacer()
            }
        }
        .padding(16).frame(width: 400)
    }
}

// MARK: - NickServ

/// Registers the current nick with NickServ (or identifies to an existing
/// account), follows the answer, and saves the password with the server.
struct NickServDialog: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var register = true
    @State private var account = ""
    @State private var password = ""
    @State private var confirm = ""
    @State private var email = ""
    @State private var code = ""
    @State private var localError: String?
    @State private var loaded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Set up NickServ").font(.headline)
            if let n = model.snap.nickservSetup {
                switch n.step {
                case "waiting": waiting(n)
                case "verify": verify(n)
                case "done": done(n)
                case "failed": failed(n)
                default: form(n)
                }
            }
        }
        .padding(16).frame(width: 480)
        .onAppear {
            if !loaded, let n = model.snap.nickservSetup {
                register = n.register
                account = n.account
                loaded = true
            }
        }
    }

    @ViewBuilder private func form(_ n: NickServSetupInfo) -> some View {
        Card {
            VStack(alignment: .leading, spacing: 8) {
                if !n.channel.isEmpty {
                    Text("\(n.channel) on \(n.server) only lets in registered nicks.").font(typo.strong)
                }
                Text("Register your nick with NickServ, or identify if it's already registered. The password is saved encrypted with the server, and 0xchat identifies on every connect from then on.")
                    .foregroundColor(pal.muted).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 4) {
                    SelectableLabel(title: "Register \(n.nick)", selected: register) { register = true; localError = nil }
                    SelectableLabel(title: "I already have an account", selected: !register) { register = false; localError = nil }
                }
                .padding(.vertical, 2)
                if register {
                    FormRow(label: "password") { Field(text: $password, secure: true, width: 260) }
                    FormRow(label: "confirm") { Field(text: $confirm, secure: true, width: 260) }
                    FormRow(label: "email") { Field(text: $email, hint: "most networks require one", width: 260) }
                } else {
                    FormRow(label: "account") { Field(text: $account, hint: n.nick, width: 260) }
                    FormRow(label: "password") { Field(text: $password, secure: true, width: 260) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        if !n.connected {
            Text("Not connected to \(n.server) — connect first.").font(typo.small).foregroundColor(pal.warning)
        }
        if let e = localError ?? n.error { Text(e).font(typo.small).foregroundColor(pal.warning) }
        HStack {
            Button(register ? "Register" : "Identify") { submit() }
                .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction).disabled(!n.connected)
            Button("Cancel") { model.nickservClose() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Spacer()
        }
    }

    private func submit() {
        if password.isEmpty { localError = "Enter a password."; return }
        if register && password != confirm { localError = "The passwords don't match."; return }
        localError = nil
        model.nickservSubmit(register: register, account: account, password: password, email: email)
    }

    @ViewBuilder private func waiting(_ n: NickServSetupInfo) -> some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text("Waiting for NickServ on \(n.server)…")
        }
        replies(n)
        Text("If NickServ answered and this doesn't move on, it may word things in a way 0xchat doesn't recognise. Save the password anyway if the reply says it worked.")
            .font(typo.small).foregroundColor(pal.muted).fixedSize(horizontal: false, vertical: true)
        HStack {
            Button("Save password anyway") { model.nickservSaveAnyway() }.buttonStyle(GhostButtonStyle())
            Button("Back") { model.nickservBack() }.buttonStyle(GhostButtonStyle())
            Spacer()
            Button("Cancel") { model.nickservClose() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
        }
    }

    @ViewBuilder private func verify(_ n: NickServSetupInfo) -> some View {
        Text(n.saved
             ? "\(n.account) is registered, and the password is saved. NickServ emailed a code to confirm the address — enter it here."
             : "Enter the code NickServ emailed to confirm the registration of \(n.account).")
            .fixedSize(horizontal: false, vertical: true)
        replies(n)
        FormRow(label: "code") { Field(text: $code, hint: "from the email", width: 220) }
        if let e = n.error { Text(e).font(typo.small).foregroundColor(pal.warning).fixedSize(horizontal: false, vertical: true) }
        HStack {
            Button("Send code") { model.nickservVerify(code) }
                .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction).disabled(code.trimmingCharacters(in: .whitespaces).isEmpty)
            Button("Later") { model.nickservClose() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Spacer()
        }
    }

    @ViewBuilder private func done(_ n: NickServSetupInfo) -> some View {
        HStack(spacing: 8) {
            GlyphView(glyph: .check, color: pal.success).frame(width: 16, height: 16)
            Text(n.register ? "\(n.account) is registered with NickServ." : "Identified as \(n.account).").font(typo.strong)
        }
        Text((n.saved ? "The password is saved for \(n.server); 0xchat identifies on every connect." : "")
             + (n.channel.isEmpty ? "" : " Joining \(n.channel)…"))
            .foregroundColor(pal.muted).fixedSize(horizontal: false, vertical: true)
        replies(n)
        HStack {
            Button("Done") { model.nickservClose() }.buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
            Spacer()
        }
    }

    @ViewBuilder private func failed(_ n: NickServSetupInfo) -> some View {
        Text("NickServ didn't accept that.").font(typo.strong)
        if let e = n.error { Text(e).foregroundColor(pal.warning).fixedSize(horizontal: false, vertical: true) }
        replies(n)
        HStack {
            Button("Back") { model.nickservBack() }.buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
            Button("Cancel") { model.nickservClose() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Spacer()
        }
    }

    @ViewBuilder private func replies(_ n: NickServSetupInfo) -> some View {
        if !n.replies.isEmpty {
            // the latest few, unscrolled: a ScrollView in a sheet has no
            // height of its own and collapsed to an empty box
            Card {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(n.replies.suffix(6).enumerated()), id: \.offset) { _, r in
                        Text("NickServ: \(r)").font(typo.small).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

// MARK: - Identity

struct IdentityDialog: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @State private var draft = IdentityInfo(nick: "", username: "", realname: "", password: "", account: "")
    @State private var loaded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Identity").font(.headline)
            Card {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Used by every server, unless a server's \"override\" is checked.").foregroundColor(pal.muted)
                    FormRow(label: "nick") { Field(text: $draft.nick, hint: "e.g. kestrel") }
                    FormRow(label: "username") { Field(text: $draft.username, hint: "e.g. guest") }
                    FormRow(label: "realname") { Field(text: $draft.realname, hint: "e.g. Jane Doe") }
                    FormRow(label: "password") { Field(text: $draft.password, hint: "server password (PASS, §3.1.1)", secure: true) }
                    FormRow(label: "account") { Field(text: $draft.account, hint: "SASL login, if not your nick") }
                }
            }
            SaveCancelRow(save: { model.identitySave(draft) }, cancel: { model.closeModal("identity") })
        }
        .padding(16).frame(width: 440)
        .onAppear {
            if let i = model.snap.identity { draft = i }
            loaded = true
        }
        .onChange(of: draft) { if loaded { model.identityEdit($0) } }
    }
}

// MARK: - Networks

struct NetworksDialog: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        if model.snap.serverEdit != nil { ServerFormView() } else { ServerListView() }
    }
}

struct ServerListView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var quickText = ""

    var body: some View {
        let snap = model.snap
        let sel = snap.activeServer.flatMap { $0 < snap.servers.count ? $0 : nil } ?? (snap.servers.isEmpty ? nil : 0)
        VStack(alignment: .leading, spacing: 10) {
            Text("Networks").font(.headline)
            if !snap.servers.isEmpty {
                Card {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Quick Access").font(typo.strong)
                        FlowLayout(spacing: 6) {
                            ForEach(Array(snap.servers.enumerated()), id: \.offset) { i, s in
                                ServerChip(name: s.name, connected: s.connected ?? false, selected: sel == i)
                                    .onTapGesture { model.serverChip(i) }
                                    .help("\(s.host):\(s.port)  ·  \(s.tls ? "TLS" : "plain")  ·  \((s.connected ?? false) ? "connected" : "not connected — click to connect")")
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            Card {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Servers").font(typo.strong)
                    if snap.servers.isEmpty {
                        HStack {
                            Text("No servers saved yet — press Add.").foregroundColor(pal.muted)
                            Spacer()
                            quickToggle
                        }
                    } else {
                        HStack(spacing: 8) {
                            Menu {
                                ForEach(Array(snap.servers.enumerated()), id: \.offset) { i, s in
                                    Button(s.name) { model.serverSelect(i) }
                                }
                            } label: {
                                HStack { Text(sel.map { snap.servers[$0].name } ?? ""); Spacer(); Image(systemName: "chevron.up.chevron.down").font(.system(size: 9)) }
                                    .padding(.horizontal, 8).padding(.vertical, 4)
                                    .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
                            }
                            .menuStyle(.borderlessButton).menuIndicator(.hidden)
                            quickToggle
                        }
                        if let sel {
                            let s = snap.servers[sel]
                            HStack(spacing: 6) {
                                Dot(color: pal.connectionDot(s.connected ?? false))
                                Text("\(s.host):\(s.port)  ·  \(s.tls ? "TLS" : "plain")  ·  \((s.connected ?? false) ? "connected" : "not connected")" + (s.auto_connect ? "  ·  auto-connect" : ""))
                                    .foregroundColor(pal.muted)
                            }
                        }
                    }
                    if snap.quickConnectOpen { Hairline().padding(.vertical, 4); quickPanel }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            actions(sel)
        }
        .padding(16).frame(width: 520)
    }

    private var quickToggle: some View {
        Button { model.quickToggle() } label: {
            GlyphView(glyph: .signal, color: model.snap.quickConnectOpen ? pal.accent : pal.text).frame(width: 22, height: 22)
                .background(RoundedRectangle(cornerRadius: radius).fill(model.snap.quickConnectOpen ? pal.sel : .clear))
                .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
        }
        .buttonStyle(.plain).help("Quick Connect")
    }

    @ViewBuilder private var quickPanel: some View {
        let parsed = model.quickParse(quickText)
        VStack(alignment: .leading, spacing: 6) {
            Caption("Quick connect address")
            HStack(spacing: 8) {
                Field(text: $quickText, hint: "ircs://host:port or host:port")
                Button("Connect") { model.quickConnect(quickText) }
                    .buttonStyle(PrimaryButtonStyle()).disabled(parsed == nil).frame(width: 92)
            }
            Text("Paste a full address — a plain host defaults to TLS on 6697.").font(typo.small).foregroundColor(pal.faint)
            if let p = parsed {
                Badge2(color: p.tls ? pal.success : pal.warning, text: "\(p.tls ? "TLS" : "Plaintext") · \(p.port)")
            } else {
                Badge2(color: pal.faint, text: "Awaiting address")
            }
        }
    }

    @ViewBuilder private func actions(_ sel: Int?) -> some View {
        let snap = model.snap
        if snap.confirmRemoveServer {
            let name = sel.map { snap.servers[$0].name } ?? ""
            Text("Remove \"\(name)\"? This can't be undone.")
            HStack {
                Button("Remove") { model.serverRemoveConfirm() }.buttonStyle(QuietDangerButtonStyle())
                Button("Cancel") { model.serverRemoveAsk(false) }.buttonStyle(GhostButtonStyle())
                Spacer()
            }
        } else if snap.confirmXdccPresets {
            Text("Prepopulate the server list with XDCC servers (\(model.presetNames().joined(separator: ", ")))? Each joins its XDCC channels on connect; servers you already saved are left alone.")
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("Add servers") { model.presetsConfirm() }.buttonStyle(PrimaryButtonStyle())
                Button("Cancel") { model.presetsAsk(false) }.buttonStyle(GhostButtonStyle())
                Spacer()
            }
        } else {
            let connected = sel.map { snap.servers[$0].connected ?? false } ?? false
            HStack {
                Button("Connect") { model.serverConnectSelected() }
                    .buttonStyle(PrimaryButtonStyle()).disabled(sel == nil || connected)
                    .help("Connect to the selected server")
                Button("Cancel") { model.closeModal("networks") }.buttonStyle(GhostButtonStyle())
                Spacer()
                Button { model.presetsAsk(true) } label: {
                    GlyphView(glyph: .listAdd, color: pal.warning).frame(width: 24, height: 24)
                }
                .buttonStyle(GhostButtonStyle()).help("Prepopulate with XDCC servers")
                Button("Add") { model.serverBeginEdit(index: nil) }.buttonStyle(GhostButtonStyle())
                Button("Edit") { model.serverBeginEdit(index: sel) }.buttonStyle(GhostButtonStyle()).disabled(sel == nil)
                Button("Remove") { model.serverRemoveAsk(true) }.buttonStyle(QuietDangerButtonStyle()).disabled(sel == nil)
            }
        }
    }
}

struct ServerChip: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var name: String
    var connected: Bool
    var selected: Bool
    var body: some View {
        Hover { hovered in
            HStack(spacing: 6) {
                Dot(color: pal.connectionDot(connected))
                Text(name).font(typo.body)
            }
            .padding(.horizontal, 10).padding(.vertical, 4)
            .background(Capsule().fill(selected ? pal.sel : (hovered ? pal.raised : .clear)))
            .overlay(Capsule().strokeBorder(selected ? pal.accent : pal.border, lineWidth: 1))
            .contentShape(Capsule())
        }
    }
}

struct Badge2: View {
    @Environment(\.typo) var typo
    var color: Color
    var text: String
    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 6, height: 6)
            Text(text).font(typo.small).foregroundColor(color)
        }
        .padding(.horizontal, 8).padding(.vertical, 3)
        .background(Capsule().fill(color.opacity(0.12)))
    }
}

struct ServerFormView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var draft: SavedServer?
    @State private var error: String?

    var body: some View {
        let editing = model.snap.editingIndex != nil
        VStack(alignment: .leading, spacing: 12) {
            Text(editing ? "Edit Server" : "Add Server").font(.headline)
            if draft != nil {
                let b = Binding<SavedServer>(get: { draft! }, set: { draft = $0; model.serverEditSet($0) })
                Card {
                    VStack(alignment: .leading, spacing: 8) {
                        Caption("Basic info")
                        FormRow(label: "name") { Field(text: b.name, hint: "e.g. Libera Chat", width: 260) }
                        FormRow(label: "host:port") {
                            HStack(spacing: 6) {
                                Field(text: b.host, hint: "irc.libera.chat", width: 180)
                                Text(":")
                                Field(text: b.port, width: 64)
                                CheckRow(title: "TLS", isOn: b.tls)
                            }
                        }
                        FormRow(label: "certificate") {
                            CheckRow(title: "must be valid", isOn: b.require_valid_cert, enabled: b.wrappedValue.tls)
                                .help("Refuse to connect when the server's certificate doesn't verify. Unchecked, 0xchat connects without verification and says so, but never sends the password or SASL login over that link.")
                        }
                        FormRow(label: "auto-join") { Field(text: b.auto_join, hint: "#general, #linux", width: 260) }
                        Caption("Identity").padding(.top, 4)
                        FormRow(label: "identity") {
                            CheckRow(title: "override the global identity", isOn: b.override_identity)
                        }
                        let o = b.wrappedValue.override_identity
                        FormRow(label: "nick") { Field(text: b.nick, hint: "e.g. kestrel", width: 260, enabled: o) }
                        FormRow(label: "username") { Field(text: b.username, hint: "e.g. guest", width: 260, enabled: o) }
                        FormRow(label: "realname") { Field(text: b.realname, hint: "e.g. Jane Doe", width: 260, enabled: o) }
                        FormRow(label: "password") { Field(text: b.password, hint: "server password (PASS, §3.1.1)", secure: true, width: 260, enabled: o) }
                        FormRow(label: "account") { Field(text: b.account, hint: "SASL login, if not your nick", width: 260, enabled: o) }
                        Caption("NickServ").padding(.top, 4)
                        FormRow(label: "NickServ password") {
                            Field(text: b.nickserv_password, hint: "sent as IDENTIFY after connecting", secure: true, width: 260)
                                .help("Saved encrypted. Channels to join wait until NickServ confirms, so ones that need a registered nick let you in.")
                        }
                        FormRow(label: "NickServ account") { Field(text: b.nickserv_account, hint: "if not your nick", width: 260) }
                        Caption("Behavior").padding(.top, 4)
                        FormRow(label: "auto-reconnect") { CheckRow(title: "", isOn: b.auto_reconnect) }
                        FormRow(label: "auto-connect") { CheckRow(title: "", isOn: b.auto_connect) }
                    }
                }
            }
            if let error { Text(error).font(typo.small).foregroundColor(pal.warning) }
            SaveCancelRow(save: {
                if !model.serverApply() {
                    error = "A server needs at least a host (plus a nickname when overriding the global identity)."
                }
            }, cancel: { model.serverCancel() })
        }
        .padding(16).frame(width: 520)
        .onAppear { draft = model.snap.serverEdit }
    }
}

// MARK: - Settings

struct SettingsDialog: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Settings").font(.headline)
            HStack(spacing: 4) {
                ForEach(["Appearance", "Chat", "Files"], id: \.self) { t in
                    SelectableLabel(title: t, selected: model.settingsTab == t) { model.settingsTab = t }
                }
            }
            Hairline()
            Card {
                VStack(alignment: .leading, spacing: 10) {
                    switch model.settingsTab {
                    case "Chat": chat
                    case "Files": files
                    default: appearance
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack {
                Button("Save") { model.menu("save"); model.closeModal("prefs") }
                    .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
                Button("Cancel") { model.closeModal("prefs") }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
                Spacer()
            }
        }
        .padding(16).frame(width: 560)
    }

    private var p: Prefs { model.snap.prefs }

    private func pref<T>(_ key: String, _ get: T) -> Binding<T> {
        Binding(get: { get }, set: { model.setPref(key, $0) })
    }

    private func pills(_ key: String, _ items: [(String, String)], current: String) -> some View {
        HStack(spacing: 4) {
            ForEach(items, id: \.0) { id, label in
                SelectableLabel(title: label, selected: current == id) { model.setPref(key, id) }
            }
        }
    }

    @ViewBuilder private var appearance: some View {
        FormRow(label: "Theme") {
            pills("themeMode", [("system", "System"), ("dark", "Dark"), ("light", "Light"), ("darcula", "Darcula")], current: p.themeMode)
        }
        FormRow(label: "Default Dark Theme") {
            Menu(p.darkTheme == "darcula" ? "Darcula" : "Default Dark") {
                Button("Default Dark") { model.setPref("darkTheme", "default") }
                Button("Darcula") { model.setPref("darkTheme", "darcula") }
            }
            .menuStyle(.borderlessButton).fixedSize()
            .help("Which dark palette \"Dark\" — and \"System\" on a dark OS — uses. Picking \"Darcula\" as the Theme above pins Darcula regardless")
        }
        FormRow(label: "Accent") {
            pills("accentMode", [("brand", "0xchat copper"), ("system", "Match system accent")], current: p.accentMode)
        }
        FormRow(label: "Transcript") {
            pills("density", [("modern", "Modern"), ("classic", "Classic")], current: p.density)
                .help("Modern groups messages by author with day dividers; Classic is one line per message")
        }
        FormRow(label: "Navigation") {
            pills("navStyle", [("modern", "Modern"), ("classic", "Classic"), ("studio", "Studio")], current: p.navStyle)
                .help("Modern is a network rail with a separate channel column; Classic is a single sidebar tree; Studio puts server and conversation tabs across the top")
        }
        FormRow(label: "App font") { FontPicker(key: "uiFont", sizeKey: "uiFontSize", choice: p.uiFont, size: p.uiFontSize) }
        FormRow(label: "Chat font") { FontPicker(key: "chatFont", sizeKey: "chatFontSize", choice: p.chatFont, size: p.chatFontSize) }
        FormRow(label: "") {
            Text("The quick brown fox jumps over the lazy dog").font(typo.body).foregroundColor(pal.muted)
        }
        FormRow(label: "Sidebar") { CheckRow(title: "Shown", isOn: pref("sidebarOpen", p.sidebarOpen)) }
        FormRow(label: "Nick list") { CheckRow(title: "Shown", isOn: pref("showUsers", p.showUsers)) }
    }

    @ViewBuilder private var chat: some View {
        FormRow(label: "Server PINGs") { CheckRow(title: "Show in server view", isOn: pref("showPings", p.showPings)) }
        FormRow(label: "MOTD") {
            VStack(alignment: .leading, spacing: 6) {
                radio("motdDisplay", "panel", "Block at top of server tab", p.motdDisplay)
                radio("motdDisplay", "tab", "Separate MOTD tab", p.motdDisplay)
                radio("motdDisplay", "inline", "In the server text", p.motdDisplay)
            }
        }
        FormRow(label: "Timestamps") {
            HStack(spacing: 14) {
                radio("timeDisplay", "off", "Off", p.timeDisplay)
                radio("timeDisplay", "short", "HH:MM", p.timeDisplay)
                radio("timeDisplay", "seconds", "HH:MM:SS", p.timeDisplay)
            }
        }
        FormRow(label: "Channels") { CheckRow(title: "Automatically rejoin previous channels", isOn: pref("autoRejoin", p.autoRejoin)) }
        FormRow(label: "Channel history") {
            VStack(alignment: .leading, spacing: 6) {
                CheckRow(title: "Save recent channel messages", isOn: pref("saveChannelHistory", p.saveChannelHistory))
                if p.saveChannelHistory {
                    HStack {
                        Text("Keep")
                        Stepper(value: Binding(get: { p.channelHistoryLines }, set: { model.setPref("channelHistoryLines", $0) }),
                                in: 50...5000, step: 50) { Text("\(p.channelHistoryLines) lines per channel") }
                    }
                }
            }
        }
    }

    private func radio(_ key: String, _ id: String, _ label: String, _ current: String) -> some View {
        Button { model.setPref(key, id) } label: {
            HStack(spacing: 6) {
                ZStack {
                    Circle().strokeBorder(current == id ? pal.accent : pal.borderStrong, lineWidth: 1)
                    if current == id { Circle().fill(pal.accent).frame(width: 8, height: 8) }
                }
                .frame(width: 14, height: 14)
                Text(label).foregroundColor(pal.text)
            }
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder private var files: some View {
        FilesPane()
    }
}

struct FilesPane: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var address = ""
    @State private var ports = ""
    @State private var info: DccInfo?

    private var p: Prefs { model.snap.prefs }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            FormRow(label: "Downloads") {
                HStack {
                    Button("Choose…") { choose() }.buttonStyle(GhostButtonStyle())
                    Text(p.downloadDir).foregroundColor(pal.muted).lineLimit(1).truncationMode(.middle).help(p.downloadDir)
                }
            }
            FormRow(label: "Download history") {
                VStack(alignment: .leading, spacing: 4) {
                    CheckRow(title: "Keep a record of downloaded files", isOn: Binding(get: { p.trackDownloads },
                                                                                       set: { model.setPref("trackDownloads", $0) }))
                    Text("Lets 0xchat recognize when an XDCC pack you're about to request is one you already have, and ask before getting it again.")
                        .font(typo.small).foregroundColor(pal.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
            FormRow(label: "XDCC Browser") {
                VStack(alignment: .leading, spacing: 6) {
                    CheckRow(title: "Save collected packs between sessions", isOn: Binding(get: { p.saveXdccPacks },
                                                                                          set: { model.setPref("saveXdccPacks", $0) }))
                    HStack(spacing: 8) {
                        CheckRow(title: "Remove packs not seen for", isOn: Binding(get: { p.xdccCleanup },
                                                                                   set: { model.setPref("xdccCleanup", $0) }))
                        Stepper(value: Binding(get: { p.xdccCleanupAfter }, set: { model.setPref("xdccCleanupAfter", $0) }),
                                in: 1...999) { Text("\(p.xdccCleanupAfter)").monospacedDigit() }
                            .disabled(!p.xdccCleanup)
                        Picker("", selection: Binding(get: { p.xdccCleanupUnit }, set: { model.setPref("xdccCleanupUnit", $0) })) {
                            Text("hours").tag("hours")
                            Text("days").tag("days")
                        }
                        .labelsHidden().pickerStyle(.menu).fixedSize()
                        .disabled(!p.xdccCleanup)
                    }
                    Text("Packs a bot hasn't announced again in that time are dropped from the browser.")
                        .font(typo.small).foregroundColor(pal.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
            FormRow(label: "Incoming transfers") {
                VStack(alignment: .leading, spacing: 4) {
                    CheckRow(title: "Automatically accept", isOn: Binding(get: { p.dccAutoAccept },
                                                                          set: { model.setPref("dccAutoAccept", $0) }))
                    if p.dccAutoAccept {
                        Text("⚠ Caution: incoming file offers — from anyone, including strangers who message you — will be downloaded without asking. Only enable this if you trust the peers and bots you exchange files with.")
                            .font(typo.small).foregroundColor(pal.warning).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            FormRow(label: "DCC address") {
                VStack(alignment: .leading, spacing: 4) {
                    Field(text: $address, hint: "automatic", width: 160)
                        .onChange(of: address) { model.setPref("dccAddress", $0); info = model.dccInfo() }
                    if let info, !info.addressValid {
                        Text("Not an IPv4 address; ignored.").font(typo.small).foregroundColor(pal.warning)
                    }
                    if let info {
                        Text("Chat and file offers advertise \(info.ip) (\(info.from)).").font(typo.small).foregroundColor(pal.muted)
                    }
                }
            }
            FormRow(label: "DCC ports") {
                VStack(alignment: .leading, spacing: 4) {
                    Field(text: $ports, hint: "any, e.g. 5000-5010", width: 160)
                        .onChange(of: ports) { model.setPref("dccPorts", $0); info = model.dccInfo() }
                    if let info, !info.portsValid {
                        Text("Not a port or range; any free port is used.").font(typo.small).foregroundColor(pal.warning)
                    }
                    Text("Behind a router, forward these ports to this computer so peers can connect to your offers.")
                        .font(typo.small).foregroundColor(pal.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .onAppear { address = p.dccAddress; ports = p.dccPorts; info = model.dccInfo() }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.directoryURL = URL(fileURLWithPath: p.downloadDir)
        if panel.runModal() == .OK, let url = panel.url { model.setPref("downloadDir", url.path) }
    }
}

struct FontPicker: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var key: String
    var sizeKey: String
    var choice: FontPref?
    var size: Double

    var body: some View {
        HStack(spacing: 8) {
            Menu(choice?.family ?? (key == "chatFont" ? "Hack (default)" : "System (default)")) {
                Button(key == "chatFont" ? "Hack (default)" : "System (default)") { model.setPref(key, NSNull()) }
                Divider()
                ForEach(NSFontManager.shared.availableFontFamilies, id: \.self) { fam in
                    Button(fam) { model.setPref(key, ["family": fam]) }
                }
            }
            .menuStyle(.borderlessButton).fixedSize()
            Stepper(value: Binding(get: { size }, set: { model.setPref(sizeKey, $0) }), in: 8...32, step: 1) {
                Text(String(format: "%.0f pt", size))
            }
        }
    }
}

/// Wraps its children onto further rows, like `horizontal_wrapped`.
struct FlowLayout: Layout {
    var spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0, maxW: CGFloat = 0
        for v in subviews {
            let s = v.sizeThatFits(.unspecified)
            if x + s.width > width, x > 0 { x = 0; y += rowH + spacing; rowH = 0 }
            x += s.width + spacing
            rowH = max(rowH, s.height)
            maxW = max(maxW, x - spacing)
        }
        return CGSize(width: maxW, height: y + rowH)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, rowH: CGFloat = 0
        for v in subviews {
            let s = v.sizeThatFits(.unspecified)
            if x + s.width > bounds.maxX, x > bounds.minX { x = bounds.minX; y += rowH + spacing; rowH = 0 }
            v.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(s))
            x += s.width + spacing
            rowH = max(rowH, s.height)
        }
    }
}
