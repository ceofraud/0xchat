import AppKit
import SwiftUI

// MARK: - helpers

/// Catches middle-clicks (close, like the egui rows) without stealing
/// ordinary clicks from the SwiftUI view beneath.
private struct MiddleClickCatcher: NSViewRepresentable {
    var action: () -> Void
    func makeNSView(context: Context) -> NSView { CatcherView(action: action) }
    func updateNSView(_ view: NSView, context: Context) { (view as? CatcherView)?.action = action }

    final class CatcherView: NSView {
        var action: () -> Void
        init(action: @escaping () -> Void) {
            self.action = action
            super.init(frame: .zero)
        }
        required init?(coder: NSCoder) { fatalError() }
        override func hitTest(_ point: NSPoint) -> NSView? {
            guard let e = NSApp.currentEvent, e.type == .otherMouseDown || e.type == .otherMouseUp else { return nil }
            return super.hitTest(point)
        }
        override func otherMouseUp(with event: NSEvent) { action() }
    }
}

extension View {
    func onMiddleClick(_ action: @escaping () -> Void) -> some View {
        overlay(MiddleClickCatcher(action: action))
    }
}

enum Badge: Equatable {
    case none
    case count(Int)
    case dot(Color)
    case any

    var visible: Bool {
        switch self {
        case .none: return false
        case .count(let n): return n > 0
        default: return true
        }
    }
}

func activityBadge(_ a: String, _ pal: Pal) -> Badge {
    switch a {
    case "message": return .dot(pal.accent)
    case "mention": return .dot(pal.danger)
    default: return .none
    }
}

/// One flat 20pt sidebar row: active rows get a neutral fill and a 2pt
/// accent bar; the accent is a marker, never a wash.
struct SidebarRow: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var depth = 0
    var lead: Color? = nil
    var icon: Glyph? = nil
    var label: String
    var badge: Badge = .none
    var active = false
    var action: () -> Void

    var body: some View {
        Hover { hovered in
            let fg = (active || badge.visible) ? pal.text : pal.muted
            ZStack(alignment: .leading) {
                Rectangle().fill(active ? pal.sel : (hovered ? pal.raised : .clear))
                if active { Rectangle().fill(pal.accent).frame(width: 2) }
                HStack(spacing: 0) {
                    if let lead {
                        Dot(color: lead).padding(.trailing, 6)
                    }
                    if let icon {
                        GlyphView(glyph: icon, color: fg).frame(width: 16, height: 16).padding(.trailing, 8)
                    }
                    Text(label).font(typo.body).foregroundColor(fg).lineLimit(1)
                    Spacer(minLength: 0)
                    switch badge {
                    case .count(let n) where n > 0:
                        Text("\(n)").font(typo.small).foregroundColor(pal.muted).padding(.trailing, 0)
                    case .dot(let c):
                        Circle().fill(c).frame(width: 8, height: 8).padding(.trailing, 2)
                    case .any:
                        Circle().fill(pal.muted).frame(width: 8, height: 8).padding(.trailing, 2)
                    default: EmptyView()
                    }
                }
                .padding(.leading, 8 + 10 * CGFloat(depth))
                .padding(.trailing, 8)
            }
            .frame(height: 20)
            .contentShape(Rectangle())
            .onTapGesture(perform: action)
        }
    }
}

/// A network-rail tile: a tinted rounded square with a glyph or monogram.
struct RailTile: View {
    @Environment(\.pal) var pal
    enum Content { case initials(String), glyph(Glyph) }
    var content: Content
    var tint: Color
    var nsTint: NSColor
    var ring: Color? = nil
    var badge: Badge = .none
    var active = false
    var help: String
    var action: () -> Void

    var body: some View {
        Hover { hovered in
            let lift: NSColor = pal.dark ? .white : .black
            let bgNS = active ? nsTint.mixed(lift, 0.22) : (hovered ? nsTint.mixed(lift, 0.12) : nsTint)
            let fg = Color(nsColor: bgNS.readable)
            let shape = RoundedRectangle(cornerRadius: 12.8)
            ZStack {
                shape.fill(Color(nsColor: bgNS))
                shape.strokeBorder(pal.border, lineWidth: 1)
                switch content {
                case .initials(let s):
                    Text(s).font(.system(size: 22)).foregroundColor(fg)
                case .glyph(let g):
                    GlyphView(glyph: g, color: fg).frame(width: 40, height: 40)
                }
                if let ring { shape.strokeBorder(ring, lineWidth: 2) }
            }
            .frame(width: 40, height: 40)
            .overlay(alignment: .bottomTrailing) {
                if let c = badgeColor {
                    ZStack {
                        Circle().fill(pal.bg).frame(width: 13, height: 13)
                        Circle().fill(c).frame(width: 10, height: 10)
                    }
                    .offset(x: 3, y: 3)
                }
            }
            .overlay(alignment: .leading) {
                if active { Rectangle().fill(pal.accent).frame(width: 2, height: 40).offset(x: -8) }
            }
            .contentShape(RoundedRectangle(cornerRadius: 12.8))
            .onTapGesture(perform: action)
            .help(help)
        }
    }

    private var badgeColor: Color? {
        switch badge {
        case .count(let n) where n > 0: return pal.danger
        case .any: return pal.danger
        case .dot(let c): return c
        default: return nil
        }
    }
}

/// The hamburger menu popover (Identity / Networks / Settings).
struct AppMenuPopover: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var withNetworks: Bool
    @Binding var shown: Bool

    var body: some View {
        VStack(spacing: 2) {
            row(.identity, "Identity") { model.menu("identity") }
            if withNetworks { row(.networks, "Networks") { model.menu("networks") } }
            row(.settings, "Settings") { model.menu("prefs") }
        }
        .padding(6)
        .frame(width: 172)
        .background(pal.surface)
    }

    private func row(_ g: Glyph, _ label: String, _ action: @escaping () -> Void) -> some View {
        Hover { hovered in
            HStack(spacing: 8) {
                GlyphView(glyph: g, color: pal.text).frame(width: 16, height: 16)
                Text(label).font(typo.body)
                Spacer()
            }
            .padding(.horizontal, 8).padding(.vertical, 5)
            .background(RoundedRectangle(cornerRadius: radius).fill(hovered ? pal.raised : .clear))
            .contentShape(Rectangle())
            .onTapGesture { shown = false; action() }
        }
    }
}

// MARK: - Modern

struct NetworkRail: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @State private var menuShown = false

    var body: some View {
        let snap = model.snap
        VStack(spacing: 0) {
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 6) {
                    ForEach(snap.sessions.filter { $0.visible }) { s in
                        RailTile(
                            content: .initials(initial(of: s.label)),
                            tint: Color(hex: s.tint), nsTint: NSColor(hex: s.tint),
                            ring: s.connected ? pal.success : nil,
                            badge: s.anyMention ? .dot(pal.danger) : (s.anyUnread ? .any : .none),
                            active: snap.active.session == s.id,
                            help: s.label
                        ) { model.activate(.server(s.id)) }
                        .contextMenu { Button("Close") { model.closeTab(.server(s.id)) } }
                        .onMiddleClick { model.closeTab(.server(s.id)) }
                    }
                    RailTile(content: .glyph(.addServer), tint: pal.surface, nsTint: NSColor(hex: snap.palette.surface),
                             help: "Networks") { model.menu("networks") }
                    Hairline().padding(.vertical, 4)
                    RailTile(content: .glyph(.transfers), tint: pal.surface, nsTint: NSColor(hex: snap.palette.surface),
                             badge: .count(model.unread(.dcc)), active: snap.active.k == "dcc", help: "Transfers") {
                        model.activate(.dcc)
                    }
                    .contextMenu { Button("Close") { model.closeTab(.dcc) } }
                    .onMiddleClick { model.closeTab(.dcc) }
                    RailTile(content: .glyph(.xdcc), tint: pal.surface, nsTint: NSColor(hex: snap.palette.surface),
                             active: snap.active.k == "xdcc", help: "XDCC Browser") { model.activate(.xdcc) }
                    .contextMenu { Button("Close") { model.closeTab(.xdcc) } }
                    .onMiddleClick { model.closeTab(.xdcc) }
                }
                .padding(.top, 6)
                .frame(maxWidth: .infinity)
            }
            VStack(spacing: 0) {
                Hairline().padding(.horizontal, 0)
                RailTile(content: .glyph(.menu), tint: pal.raised, nsTint: NSColor(hex: snap.palette.raised),
                         active: snap.modals.identity || snap.modals.networks || snap.modals.prefs, help: "Menu") {
                    menuShown.toggle()
                }
                .padding(.top, 6).padding(.bottom, 8)
                .popover(isPresented: $menuShown, arrowEdge: .trailing) {
                    AppMenuPopover(withNetworks: true, shown: $menuShown)
                }
            }
        }
        .overlay(alignment: .trailing) { VHairline() }
        .background(pal.bg)
    }

    private func initial(of label: String) -> String {
        if let c = label.first(where: { $0.isLetter || $0.isNumber }) ?? label.first { return String(c).uppercased() }
        return ""
    }
}

struct ChannelColumn: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @AppStorage("channelColumnWidth") private var width: Double = 180
    @State private var dragStart: Double?

    var body: some View {
        HStack(spacing: 0) {
            column.frame(width: width)
            VHairline()
                .overlay(Color.clear.frame(width: 6).contentShape(Rectangle()).onHover { inside in
                    if inside { NSCursor.resizeLeftRight.push() } else { NSCursor.pop() }
                }.gesture(DragGesture(minimumDistance: 1).onChanged { g in
                    if dragStart == nil { dragStart = width }
                    width = min(280, max(140, (dragStart ?? width) + g.translation.width))
                }.onEnded { _ in dragStart = nil }))
        }
        .background(pal.bg)
    }

    @ViewBuilder var column: some View {
        if let s = model.scopedSession {
            let active = model.snap.active
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 6) {
                    Dot(color: pal.connectionDot(s.connected))
                    Text(s.label).font(typo.strong).lineLimit(1)
                }
                .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 4)
                Hairline()
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        Caption("Server").padding(.horizontal, 8).padding(.top, 4).padding(.bottom, 2)
                        SidebarRow(label: "Server log", badge: activityBadge(s.activity, pal),
                                   active: active == .server(s.id)) { model.activate(.server(s.id)) }
                            .contextMenu { Button("Close") { model.closeTab(.server(s.id)) } }
                            .onMiddleClick { model.closeTab(.server(s.id)) }
                        ListMotdRows(s: s, depth: 0)
                        if !s.channels.isEmpty {
                            Caption("Channels").padding(.horizontal, 8).padding(.top, 8).padding(.bottom, 2)
                            ChannelRows(s: s, depth: 0)
                        }
                        if !s.dms.isEmpty || !s.dccChats.isEmpty {
                            Caption("Direct").padding(.horizontal, 8).padding(.top, 8).padding(.bottom, 2)
                            DmRows(s: s, depth: 0)
                        }
                    }
                }
            }
        } else {
            VStack {
                Text("No network selected").foregroundColor(pal.muted).padding(.top, 24)
                Spacer()
            }
        }
    }
}

/// The channel-list/MOTD, channel and DM/DCC rows for one session; the
/// Modern column and the Classic tree share them (only `depth` differs).
struct ListMotdRows: View {
    @EnvironmentObject var model: AppModel
    var s: SessionInfo
    var depth: Int
    var body: some View {
        let active = model.snap.active
        if s.channelListOpen {
            SidebarRow(depth: depth, label: "Channel list", active: active == .channelList(s.id)) {
                model.activate(.channelList(s.id))
            }
            .contextMenu { Button("Close") { model.closeTab(.channelList(s.id)) } }
            .onMiddleClick { model.closeTab(.channelList(s.id)) }
        }
        if s.motdOpen {
            SidebarRow(depth: depth, label: "MOTD", active: active == .motd(s.id)) { model.activate(.motd(s.id)) }
                .contextMenu { Button("Close") { model.closeTab(.motd(s.id)) } }
                .onMiddleClick { model.closeTab(.motd(s.id)) }
        }
    }
}

struct ChannelRows: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var s: SessionInfo
    var depth: Int
    var body: some View {
        let active = model.snap.active
        ForEach(s.channels) { c in
            let tab = TabRef.channel(s.id, c.id)
            SidebarRow(depth: depth, label: c.name, badge: activityBadge(c.activity, pal), active: active == tab) {
                model.activate(tab)
            }
            .contextMenu {
                Button("Close") { model.closeTab(tab) }
                Divider()
                Button("Rejoin") { model.rejoinChannel(tab) }
            }
            .onMiddleClick { model.closeTab(tab) }
        }
    }
}

struct DmRows: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var s: SessionInfo
    var depth: Int
    var body: some View {
        let active = model.snap.active
        ForEach(s.dms) { d in
            let tab = TabRef.privateChat(s.id, d.id)
            SidebarRow(depth: depth, label: "@" + d.nick, badge: activityBadge(d.activity, pal), active: active == tab) {
                model.activate(tab)
            }
            .contextMenu { Button("Close") { model.closeTab(tab) } }
            .onMiddleClick { model.closeTab(tab) }
        }
        ForEach(s.dccChats) { c in
            let tab = TabRef.dccChat(c.id)
            SidebarRow(depth: depth, lead: pal.faint, label: c.peer + " · dcc", badge: .count(c.unread),
                       active: active == tab) { model.activate(tab) }
                .contextMenu { Button("Close") { model.closeTab(tab) } }
                .onMiddleClick { model.closeTab(tab) }
        }
    }
}

// MARK: - Classic

struct ClassicSidebar: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var menuShown = false

    var body: some View {
        let snap = model.snap
        let active = snap.active
        VStack(alignment: .leading, spacing: 0) {
            Text("0xchat").font(typo.small).foregroundColor(pal.muted).padding(.leading, 8).padding(.top, 2)
            Spacer().frame(height: 4)
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(snap.sessions.filter { $0.visible }) { s in
                        SidebarRow(lead: pal.connectionDot(s.connected), label: s.label,
                                   badge: activityBadge(s.activity, pal), active: active == .server(s.id)) {
                            model.activate(.server(s.id))
                        }
                        .contextMenu { Button("Close") { model.closeTab(.server(s.id)) } }
                        .onMiddleClick { model.closeTab(.server(s.id)) }
                        ListMotdRows(s: s, depth: 1)
                        ChannelRows(s: s, depth: 1)
                        DmRows(s: s, depth: 1)
                        Spacer().frame(height: 4)
                    }
                }
            }
            VStack(spacing: 0) {
                Hairline()
                SidebarRow(icon: .networks, label: "Networks", active: snap.modals.networks) { model.menu("networks") }
                SidebarRow(icon: .transfers, label: "Transfers", badge: .count(model.unread(.dcc)),
                           active: active.k == "dcc") { model.activate(.dcc) }
                    .contextMenu { Button("Close") { model.closeTab(.dcc) } }
                    .onMiddleClick { model.closeTab(.dcc) }
                SidebarRow(icon: .xdcc, label: "XDCC Browser", active: active.k == "xdcc") { model.activate(.xdcc) }
                    .contextMenu { Button("Close") { model.closeTab(.xdcc) } }
                    .onMiddleClick { model.closeTab(.xdcc) }
                SidebarRow(icon: .menu, label: "Menu", active: snap.modals.identity || snap.modals.prefs) { menuShown.toggle() }
                    .help("Menu")
                    .popover(isPresented: $menuShown, arrowEdge: .trailing) {
                        AppMenuPopover(withNetworks: false, shown: $menuShown)
                    }
            }
            .padding(.vertical, 4)
        }
        .background(pal.bg)
    }
}

struct ClassicStrip: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    var body: some View {
        ZStack(alignment: .top) {
            pal.bg
            VStack(spacing: 8) {
                ForEach(model.snap.sessions) { s in
                    ZStack {
                        if s.anyMention { Circle().fill(pal.danger).frame(width: 10, height: 10) }
                        else if s.anyUnread { Circle().strokeBorder(pal.accent, lineWidth: 1).frame(width: 10, height: 10) }
                        Circle().fill(pal.connectionDot(s.connected)).frame(width: 6, height: 6)
                    }
                }
                if model.snap.dcc.active > 0 { Circle().fill(pal.accent).frame(width: 6, height: 6) }
            }
            .padding(.top, 10)
        }
        .contentShape(Rectangle())
        .onTapGesture { model.setPref("sidebarOpen", true) }
        .help("Show sidebar")
    }
}

// MARK: - Studio

struct StudioChrome: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var lastNetwork: UInt64?
    @State private var menuShown = false

    private var network: UInt64? {
        let snap = model.snap
        if let s = model.scopedSession, snap.active.session != nil || snap.active.k == "dccChat" { return s.id }
        if let l = lastNetwork, snap.sessions.contains(where: { $0.id == l && $0.visible }) { return l }
        return snap.sessions.first { $0.visible }?.id
    }

    var body: some View {
        let snap = model.snap
        let net = network
        let highlighted: UInt64? = model.scopedSession.flatMap { snap.active.session != nil || snap.active.k == "dccChat" ? $0.id : nil }
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        if !snap.sessions.contains(where: { $0.visible }) {
                            Text("No servers").foregroundColor(pal.muted)
                        }
                        ForEach(snap.sessions.filter { $0.visible }) { s in
                            let badge: Badge = s.anyMention ? .dot(pal.danger) : (s.anyUnread ? .dot(pal.accent) : .none)
                            StudioTab(label: s.label, selected: highlighted == s.id, badge: badge) {
                                lastNetwork = s.id
                                model.activate(.server(s.id))
                            }
                            .contextMenu { Button("Close") { model.closeTab(.server(s.id)) } }
                            .onMiddleClick { model.closeTab(.server(s.id)) }
                        }
                    }
                    .padding(.horizontal, 6)
                }
                Button { model.menu("networks") } label: { StudioButtonLabel(glyph: .networks, text: "Networks") }
                    .buttonStyle(GhostButtonStyle())
                Button { model.activate(.dcc) } label: {
                    StudioButtonLabel(glyph: .transfers,
                                      text: model.unread(.dcc) > 0 ? "Transfers · \(model.unread(.dcc))" : "Transfers")
                }
                .buttonStyle(GhostButtonStyle())
                Button { model.activate(.xdcc) } label: { StudioButtonLabel(glyph: .xdcc, text: "XDCC") }
                    .buttonStyle(GhostButtonStyle())
                Button { menuShown.toggle() } label: { StudioButtonLabel(glyph: .menu, text: "Menu") }
                    .buttonStyle(GhostButtonStyle())
                    .popover(isPresented: $menuShown, arrowEdge: .bottom) {
                        AppMenuPopover(withNetworks: false, shown: $menuShown)
                    }
                    .padding(.trailing, 6)
            }
            .padding(.vertical, 3)
            Hairline()
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    if let net, let s = model.session(net) {
                        let active = snap.active
                        StudioTab(label: "Server", selected: active == .server(net), badge: activityBadge(s.activity, pal)) {
                            model.activate(.server(net))
                        }
                        .contextMenu { Button("Close") { model.closeTab(.server(net)) } }
                        if s.channelListOpen {
                            StudioTab(label: "Channel list", selected: active == .channelList(net), badge: .none) {
                                model.activate(.channelList(net))
                            }
                            .contextMenu { Button("Close") { model.closeTab(.channelList(net)) } }
                        }
                        if s.motdOpen {
                            StudioTab(label: "MOTD", selected: active == .motd(net), badge: .none) { model.activate(.motd(net)) }
                                .contextMenu { Button("Close") { model.closeTab(.motd(net)) } }
                        }
                        ForEach(s.channels) { c in
                            let tab = TabRef.channel(net, c.id)
                            StudioTab(label: c.name, selected: active == tab, badge: activityBadge(c.activity, pal)) {
                                model.activate(tab)
                            }
                            .contextMenu {
                                Button("Close") { model.closeTab(tab) }
                                Divider()
                                Button("Rejoin") { model.rejoinChannel(tab) }
                            }
                            .onMiddleClick { model.closeTab(tab) }
                        }
                        ForEach(s.dms) { d in
                            let tab = TabRef.privateChat(net, d.id)
                            StudioTab(label: "@" + d.nick, selected: active == tab, badge: activityBadge(d.activity, pal)) {
                                model.activate(tab)
                            }
                            .contextMenu { Button("Close") { model.closeTab(tab) } }
                            .onMiddleClick { model.closeTab(tab) }
                        }
                        ForEach(s.dccChats) { c in
                            let tab = TabRef.dccChat(c.id)
                            StudioTab(label: c.peer + " (chat)", selected: active == tab,
                                      badge: c.unread > 0 ? .dot(pal.danger) : .none) { model.activate(tab) }
                                .contextMenu { Button("Close") { model.closeTab(tab) } }
                        }
                    } else {
                        Text("Connect to a network to start a conversation").foregroundColor(pal.muted)
                    }
                }
                .padding(.horizontal, 6)
            }
            .padding(.vertical, 3)
        }
        .background(pal.bg)
        .onChange(of: snap.active) { _ in if let s = model.scopedSession, snap.active.session != nil { lastNetwork = s.id } }
    }
}

struct StudioTab: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var label: String
    var selected: Bool
    var badge: Badge
    var action: () -> Void

    var body: some View {
        Hover { hovered in
            Text(label).font(typo.body)
                .foregroundColor(selected ? pal.text : pal.muted)
                .padding(.horizontal, 8).padding(.vertical, 3)
                .background(RoundedRectangle(cornerRadius: radius - 2).fill(selected ? pal.sel : (hovered ? pal.raised : .clear)))
                .overlay(alignment: .topTrailing) {
                    if badge.visible {
                        Circle().fill(badgeColor).frame(width: 6, height: 6).offset(x: -2, y: 3)
                    }
                }
                .contentShape(Rectangle())
                .onTapGesture(perform: action)
        }
    }

    private var badgeColor: Color {
        switch badge {
        case .dot(let c): return c
        case .count: return pal.danger
        default: return pal.accent
        }
    }
}

struct StudioButtonLabel: View {
    @Environment(\.pal) var pal
    var glyph: Glyph
    var text: String
    var body: some View {
        HStack(spacing: 6) {
            GlyphView(glyph: glyph, color: pal.text).frame(width: 16, height: 16)
            Text(text)
        }
    }
}
