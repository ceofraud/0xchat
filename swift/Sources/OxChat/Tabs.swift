import AppKit
import SwiftUI

// MARK: - shared bits

/// Styled mIRC runs as one SwiftUI `Text`.
func runsText(_ runs: [Run], italic: Bool = false) -> Text {
    runs.reduce(Text("")) { acc, r in
        var t = Text(r.t).foregroundColor(Color(hex: r.c))
        if r.b == true { t = t.bold() }
        if r.i == true || italic { t = t.italic() }
        if r.u == true { t = t.underline() }
        return acc + t
    }
}

/// NSMenu item that runs a closure.
final class BlockItem: NSMenuItem {
    private let block: () -> Void
    init(_ title: String, enabled: Bool = true, _ block: @escaping () -> Void) {
        self.block = block
        super.init(title: title, action: #selector(fire), keyEquivalent: "")
        target = self
        isEnabled = enabled
    }
    required init(coder: NSCoder) { fatalError() }
    @objc private func fire() { block() }
}

extension AppModel {
    /// The right-click menu for a nick in a transcript.
    func nickMenu(_ nick: String) -> NSMenu {
        let m = NSMenu()
        m.addItem(BlockItem("Message") { self.userAction("dm", nick: nick) })
        m.addItem(BlockItem("Notice") { self.userAction("notice", nick: nick) })
        m.addItem(BlockItem("Whois") { self.userAction("whois", nick: nick) })
        m.addItem(BlockItem("Who") { self.userAction("who", nick: nick) })
        let ctcp = NSMenuItem(title: "CTCP", action: nil, keyEquivalent: "")
        let sub = NSMenu()
        sub.addItem(BlockItem("Ping") { self.userAction("ctcp", nick: nick, extra: ["kind": "PING"]) })
        sub.addItem(BlockItem("Time") { self.userAction("ctcp", nick: nick, extra: ["kind": "TIME"]) })
        sub.addItem(BlockItem("Version") { self.userAction("ctcp", nick: nick, extra: ["kind": "VERSION"]) })
        ctcp.submenu = sub
        m.addItem(ctcp)
        return m
    }

    func channelMenu(_ channel: String) -> NSMenu {
        let m = NSMenu()
        m.addItem(BlockItem("Join \(channel)") { self.join(channel) })
        return m
    }

    var transcriptActions: TranscriptActions {
        TranscriptActions(
            nickClick: { [unowned self] in insertNick($0) },
            nickMenu: { [unowned self] in nickMenu($0) },
            channelJoin: { [unowned self] in join($0) },
            channelMenu: { [unowned self] in channelMenu($0) },
            toggleRun: { [unowned self] in toggleRun($0) },
            loadEarlier: { [unowned self] in loadEarlier() })
    }
}

/// The transcript for the active tab, wired to the model.
struct TranscriptPane: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        TranscriptView(
            rows: model.transcript.rows,
            more: model.transcript.more ?? false,
            pal: pal, typo: typo,
            grouped: model.snap.prefs.density == "modern",
            identity: "\(model.snap.active.json)",
            actions: model.transcriptActions)
    }
}

/// A titled, dismissible section above a transcript (MOTD, WHOIS, WHO).
struct DismissibleSection<Content: View>: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var title: String
    var onDismiss: () -> Void
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title).font(typo.strong)
                Spacer()
                Button(action: onDismiss) {
                    GlyphView(glyph: .cross, color: pal.muted).frame(width: 14, height: 14)
                }
                .buttonStyle(.plain).help("Dismiss")
            }
            content
        }
        .padding(10)
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
    }
}

struct WhoisSection: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.typo) var typo
    var title: String
    var w: WhoisInfo
    var key: String

    var body: some View {
        DismissibleSection(title: "\(title): \(w.nick)", onDismiss: { model.dismiss(key) }) {
            Text("\(w.nick)!\(w.user)@\(w.host)")
            if !w.realname.isEmpty { Text("Real name: ") + runsText(w.realname) }
            if !w.channels.isEmpty { Text("Channels: \(w.channels)") }
            if !w.server.isEmpty { Text("Server: \(w.server)" + (w.serverInfo.isEmpty ? "" : " (\(w.serverInfo))")) }
            if let idle = w.idleSecs { Text("Idle: \(idle) seconds") }
            if let away = w.away { Text("Away: \(away)") }
            if w.operator { Text("IRC operator: yes") }
        }
    }
}

struct WhoSection: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var who: WhoInfo

    var body: some View {
        let total = who.rows.count + who.dropped
        let title = who.dropped == 0 ? "WHO (\(who.rows.count) users)" : "WHO (\(total) users, first \(who.rows.count) shown)"
        DismissibleSection(title: title, onDismiss: { model.dismiss("who") }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) {
                        col("Nick", 110); col("User@Host", 220); col("Server", 150); col("Flags", 50)
                        Text("Real name").foregroundColor(pal.muted)
                        Spacer()
                    }
                    ForEach(Array(who.rows.enumerated()), id: \.offset) { _, r in
                        HStack(spacing: 8) {
                            mono(r.nick, 110); mono(r.userhost, 220); mono(r.server, 150); mono(r.flags, 50)
                            runsText(r.realname).lineLimit(1)
                            Spacer()
                        }
                    }
                }
            }
            .frame(maxHeight: 160)
        }
    }

    private func col(_ t: String, _ w: CGFloat) -> some View {
        Text(t).foregroundColor(pal.muted).frame(width: w, alignment: .leading)
    }

    private func mono(_ t: String, _ w: CGFloat) -> some View {
        Text(t).font(typo.mono).lineLimit(1).frame(width: w, alignment: .leading)
    }
}

/// WHOIS / WHOWAS / WHO results, when the query was asked from this tab.
struct WhoPanels: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        let d = model.snap.detail
        if d.whois != nil || d.whowas != nil || !(d.who?.rows.isEmpty ?? true) {
            VStack(spacing: 8) {
                if let w = d.whois { WhoisSection(title: "Whois", w: w, key: "whois") }
                if let w = d.whowas { WhoisSection(title: "Whowas", w: w, key: "whowas") }
                if let who = d.who, !who.rows.isEmpty { WhoSection(who: who) }
            }
        }
    }
}

// MARK: - channel

struct ChannelTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        let d = model.snap.detail
        HStack(alignment: .top, spacing: 0) {
            VStack(spacing: 8) {
                WhoPanels()
                HeaderBox {
                    HStack(spacing: 8) {
                        Text(d.name ?? "").font(typo.strong).lineLimit(1).fixedSize()
                        if let m = d.modes, !m.isEmpty { Text("[\(m)]").font(typo.mono).fixedSize() }
                        if let c = d.created { Text("created \(c)").foregroundColor(pal.muted).fixedSize() }
                        if let t = d.topic, !t.isEmpty {
                            Rectangle().fill(pal.border).frame(width: 1, height: 16)
                            runsText(d.topicRuns ?? [], italic: true).lineLimit(1).truncationMode(.tail)
                        } else {
                            Rectangle().fill(pal.border).frame(width: 1, height: 16)
                            Text("(no topic)").foregroundColor(pal.muted)
                        }
                        Spacer(minLength: 0)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                TranscriptPane()
            }
            .padding(.leading, 8).padding(.vertical, 8).padding(.trailing, model.snap.prefs.showUsers ? 0 : 8)
            if model.snap.prefs.showUsers {
                VHairline().padding(.horizontal, 8)
                UsersPanel().frame(width: 160).padding(.trailing, 8).padding(.vertical, 8)
            }
        }
    }
}

struct UsersPanel: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        let d = model.snap.detail
        let u = model.users
        VStack(spacing: 8) {
            HeaderBox {
                Text("Users (\(d.userCount ?? u.users.count))").frame(maxWidth: .infinity, alignment: .leading)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(u.users.enumerated()), id: \.offset) { _, row in
                        UserRow(user: row, me: u.nick ?? "")
                    }
                }
                .padding(.horizontal, 2)
            }
        }
    }
}

struct UserRow: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var user: UserEntry
    var me: String
    private var display: String { user.display }
    private var nick: String { user.nick }

    var body: some View {
        Hover { hovered in
            Text(display).font(typo.body).lineLimit(1)
                .foregroundColor(user.away ? pal.muted : nil)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 8).padding(.vertical, 2)
                .frame(minHeight: 22)
                .background(RoundedRectangle(cornerRadius: radius - 2).fill(hovered ? pal.raised : .clear))
                .contentShape(Rectangle())
                .onTapGesture(count: 2) {
                    if nick.lowercased() != me.lowercased() { model.userAction("dm", nick: nick) }
                }
                .contextMenu { menu }
                .help(user.tooltip ?? "")
        }
    }

    @ViewBuilder var menu: some View {
        Button("Message") { model.userAction("dm", nick: nick) }
        Button("Notice") { model.userAction("notice", nick: nick) }
        Button("Whois") { model.userAction("whois", nick: nick) }
        Button("Who") { model.userAction("who", nick: nick) }
        Divider()
        Menu("CTCP") {
            Button("Ping") { model.userAction("ctcp", nick: nick, extra: ["kind": "PING"]) }
            Button("Time") { model.userAction("ctcp", nick: nick, extra: ["kind": "TIME"]) }
            Button("Version") { model.userAction("ctcp", nick: nick, extra: ["kind": "VERSION"]) }
        }
        Divider()
        Button("Op") { model.userAction("op", nick: nick, extra: ["add": true]) }.disabled(!user.allows("op"))
        Button("Deop") { model.userAction("op", nick: nick, extra: ["add": false]) }.disabled(!user.allows("deop"))
        Button("Voice") { model.userAction("voice", nick: nick, extra: ["add": true]) }.disabled(!user.allows("voice"))
        Button("Devoice") { model.userAction("voice", nick: nick, extra: ["add": false]) }.disabled(!user.allows("devoice"))
        Divider()
        Button("Kick") { model.userAction("kick", nick: nick) }.disabled(!user.allows("kick"))
        Button("Ban") { model.userAction("ban", nick: nick) }.disabled(!user.allows("ban"))
        Button("Unban") { model.userAction("unban", nick: nick) }.disabled(!user.allows("unban"))
    }
}

// MARK: - private, DCC chat, server, MOTD

struct PrivateTab: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        VStack(spacing: 8) {
            WhoPanels()
            HeaderBox {
                Text("\(model.snap.detail.nick ?? "") (DM)").font(Typo(model.snap.prefs).strong)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            TranscriptPane()
        }
        .padding(8)
    }
}

struct DccChatTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var body: some View {
        let d = model.snap.detail
        VStack(spacing: 8) {
            HeaderBox {
                HStack(spacing: 8) {
                    Text("\(d.peer ?? "") (DCC Chat)").font(typo.strong)
                    Rectangle().fill(pal.border).frame(width: 1, height: 16)
                    Text(state(d.chatState)).foregroundColor(pal.muted)
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            TranscriptPane()
        }
        .padding(8)
    }

    private func state(_ s: String?) -> String {
        switch s {
        case "waiting": return "waiting for connection…"
        case "open": return "connected"
        default: return "closed"
        }
    }
}

struct ServerTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        let d = model.snap.detail
        let s = model.session(model.snap.active.s)
        VStack(spacing: 8) {
            if let s {
                HeaderBox {
                    HStack(spacing: 8) {
                        Text(s.label).font(typo.strong)
                        Rectangle().fill(pal.border).frame(width: 1, height: 16)
                        Text("\(s.host):\(s.port)").font(typo.mono)
                        Text(s.tlsBadge).font(typo.small)
                            .foregroundColor(s.tls && s.tlsUnverified ? pal.warning : (s.tls ? pal.accent : pal.muted))
                        Rectangle().fill(pal.border).frame(width: 1, height: 16)
                        Dot(color: Color(hex: s.statusColor).opacity(1), size: 7)
                        Text(s.state).foregroundColor(Color(hex: s.statusColor))
                        Spacer(minLength: 0)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if let motd = d.motd, !motd.isEmpty {
                DismissibleSection(title: "Message of the day", onDismiss: { model.dismiss("motd") }) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(motd.enumerated()), id: \.offset) { _, line in
                                runsText(line).font(typo.mono).frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                    .frame(maxHeight: 160)
                }
            }
            if let inv = d.invites, !inv.isEmpty, let sid = s?.id {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Pending invites").font(typo.strong)
                    ForEach(Array(inv.enumerated()), id: \.offset) { i, v in
                        HStack {
                            Text("\(v.from) invites you to \(v.channel)")
                            Button("Join") { model.invite(session: sid, index: i, accept: true) }
                                .buttonStyle(GhostButtonStyle()).help("Accept the invite")
                            Button("×") { model.invite(session: sid, index: i, accept: false) }
                                .buttonStyle(GhostButtonStyle()).help("Dismiss")
                        }
                    }
                    Hairline()
                }
            }
            WhoPanels()
            TranscriptPane()
        }
        .padding(8)
    }
}

struct MotdTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var body: some View {
        let lines = model.snap.detail.motd ?? []
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Message of the day").font(typo.strong)
                Text("\(lines.count) line(s) — close the tab to dismiss").foregroundColor(pal.muted)
            }
            Hairline()
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                        runsText(line).font(typo.mono).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .padding(8)
    }
}

// MARK: - channel list

struct ChannelListTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var filter = ""
    @State private var selected: String?

    var body: some View {
        let d = model.snap.detail
        let sid = model.snap.active.s ?? 0
        VStack(spacing: 8) {
            HeaderBox {
                HStack(spacing: 8) {
                    Text("Filter:")
                    TextField("name or topic…", text: $filter)
                        .textFieldStyle(.plain).padding(.horizontal, 8).padding(.vertical, 3)
                        .background(RoundedRectangle(cornerRadius: radius).fill(pal.well))
                        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
                        .frame(maxWidth: 260)
                        .onChange(of: filter) { model.channelListSet(session: sid, filter: $0) }
                    Text((d.filter ?? "").isEmpty ? "\(model.listData.total) channels"
                         : "\(model.listData.total) of \(model.listData.all) channels")
                    if d.listComplete != true { Text("loading…").foregroundColor(pal.muted) }
                    Spacer()
                }
            }
            HStack(spacing: 0) {
                header("Channel", "name", 220)
                header("Users", "users", 80)
                header("Modes", "modes", 90).padding(.leading, 10)
                header("Topic", "topic", nil)
            }
            .font(typo.mono)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(model.listData.rows) { r in
                        if r.id == model.listData.rows.last?.id { Color.clear.frame(height: 0).onAppear { model.moreChannels() } }
                        HStack(spacing: 0) {
                            Text(r.name).frame(width: 220, alignment: .leading).lineLimit(1)
                            Text("\(r.users)").frame(width: 80, alignment: .trailing)
                            Text(r.modes).frame(width: 90, alignment: .leading).padding(.leading, 10).lineLimit(1)
                            Group {
                                if let runs = r.topicRuns { runsText(runs) } else { Text(r.topic ?? "") }
                            }
                            .lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .font(typo.mono)
                        .padding(.vertical, 2).padding(.horizontal, 2)
                        .background(selected == r.name ? pal.sel : .clear)
                        .contentShape(Rectangle())
                        .onTapGesture(count: 2) { model.join(r.name) }
                        .onTapGesture { selected = r.name }
                        .contextMenu { Button("Join \(r.name)") { model.join(r.name) } }
                    }
                }
            }
        }
        .padding(8)
        .onAppear { filter = d.filter ?? "" }
    }

    private func header(_ title: String, _ key: String, _ width: CGFloat?) -> some View {
        let d = model.snap.detail
        let sid = model.snap.active.s ?? 0
        let active = d.sort == key
        return Button {
            model.channelListSet(session: sid, sort: key, asc: active ? !(d.asc ?? false) : (key == "name" || key == "topic"))
        } label: {
            Text(title + (active ? ((d.asc ?? false) ? " ▲" : " ▼") : ""))
                .frame(width: width, alignment: key == "users" ? .trailing : .leading)
                .frame(maxWidth: width == nil ? .infinity : nil, alignment: .leading)
        }
        .buttonStyle(.plain)
    }
}

// MARK: - first run

struct EmptyTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        let fr = model.snap.firstRun
        GeometryReader { geo in
            VStack(spacing: 0) {
                Spacer().frame(height: max(0, geo.size.height * 0.3))
                if let img = resourceURL("logo", "png").flatMap({ NSImage(contentsOf: $0) }) {
                    Image(nsImage: img).resizable().interpolation(.high).frame(width: 64, height: 64)
                }
                Text("0xchat").font(.system(size: 28, weight: .semibold)).padding(.top, 10)
                VStack(alignment: .leading, spacing: 0) {
                    Text("Quickstart").font(typo.strong).padding(.top, 8)
                    Hairline().padding(.top, 4).padding(.bottom, 12)
                    VStack(alignment: .leading, spacing: 10) {
                        step("1. Setup an Identity", "Identity", done: fr.identityConfigured) { model.menu("identity") }
                        step("2. Connect to a Server", "Networks", done: fr.anyConnected) { model.menu("networks") }
                        step("3. Restore Connections", "Restore Connections", done: fr.restore == 0) { model.menu("restore") }
                        HStack(spacing: 12) { Text("4. Chat!").frame(width: 148, alignment: .leading); Color.clear.frame(width: 160, height: 24) }
                    }
                }
                .frame(width: 320 + 0)
                Spacer()
            }
            .frame(maxWidth: .infinity)
        }
    }

    private func step(_ text: String, _ button: String, done: Bool, _ action: @escaping () -> Void) -> some View {
        HStack(spacing: 12) {
            Text(text).frame(width: 148, alignment: .leading)
            Button(button, action: action).buttonStyle(GhostButtonStyle()).frame(width: 160)
        }
    }
}
