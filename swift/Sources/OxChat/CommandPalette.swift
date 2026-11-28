import AppKit
import SwiftUI

/// ⌘K: jump to a conversation, run a slash command, connect a saved
/// network, reach a Settings page, or request an XDCC pack.
struct CommandPaletteView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @State private var query = ""
    @State private var index = 0
    @State private var commands: [CmdMatch] = []
    /// Computed when the query changes, not on every render: the pack
    /// search walks the whole XDCC catalogue.
    @State private var list: [Entry] = []
    @FocusState private var focused: Bool

    struct Entry: Identifiable {
        var id: String
        var label: String
        var hint: String
        var run: () -> Void
    }

    private func catalog() -> [Entry] {
        let snap = model.snap
        var out: [Entry] = []
        let multi = snap.sessions.count > 1
        func go(_ tab: TabRef, _ label: String) {
            out.append(Entry(id: "tab\(tab.json)", label: label, hint: "Go to") { model.activate(tab) })
        }
        for s in snap.sessions {
            let prefix = multi ? "\(s.label): " : ""
            if s.connected || s.connecting { go(.server(s.id), s.label) }
            if s.channelListOpen { go(.channelList(s.id), prefix + "Channel list") }
            if s.motdOpen { go(.motd(s.id), prefix + "MOTD") }
            for c in s.channels { go(.channel(s.id, c.id), prefix + c.name) }
            for d in s.dms { go(.privateChat(s.id, d.id), prefix + "@" + d.nick) }
        }
        if snap.dccOpen { go(.dcc, "DCC") }
        if snap.xdccOpen { go(.xdcc, "XDCC Browser") }
        for s in snap.sessions { for c in s.dccChats { go(.dccChat(c.id), "\(c.peer) (Chat)") } }
        for c in commands {
            out.append(Entry(id: "cmd\(c.name)", label: "/\(c.name) \(c.usage)", hint: c.help) { model.prefill("/\(c.name) ") })
        }
        for (i, s) in snap.servers.enumerated() {
            out.append(Entry(id: "srv\(i)", label: s.label ?? s.name, hint: "Connect") { model.menu("connect_server", ["index": i]) })
        }
        out.append(Entry(id: "identity", label: "Identity…", hint: "Settings") { model.menu("identity") })
        out.append(Entry(id: "networks", label: "Networks…", hint: "Settings") { model.menu("networks") })
        for t in ["Appearance", "Chat", "Files"] {
            out.append(Entry(id: "set\(t)", label: "Settings: \(t)", hint: "Settings") {
                model.settingsTab = t
                model.menu("prefs")
            })
        }
        out.append(Entry(id: "about", label: "About 0xchat", hint: "") { model.menu("about") })
        return out
    }

    private func results() -> [Entry] {
        let q = query.lowercased()
        var scored: [(Int, Int, Entry)] = []
        for (i, e) in catalog().enumerated() {
            let l = e.label.lowercased(), h = e.hint.lowercased()
            let s: Int?
            if q.isEmpty { s = 2 }
            else if l.hasPrefix(q) { s = 0 }
            else if l.contains(q) { s = 1 }
            else if h.contains(q) { s = 2 }
            else { s = nil }
            if let s { scored.append((s, i, e)) }
        }
        scored.sort { ($0.0, $0.1) < ($1.0, $1.1) }
        var out = scored.prefix(20).map { $0.2 }
        if out.count < 20, !q.isEmpty, let packs = model.xdccSearch(query) {
            for p in packs.rows.prefix(20 - out.count) {
                out.append(Entry(id: "pack\(p.index)", label: p.filename, hint: "\(p.bot) · \(p.channel) · \(p.size)") {
                    model.requestPack(p)
                })
            }
        }
        return out
    }

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.001).onTapGesture { close() }
            VStack(spacing: 0) {
                TextField("Type a command, channel, or pack…", text: $query)
                    .textFieldStyle(.plain).font(typo.body)
                    .padding(10).focused($focused)
                    .onSubmit { choose(list) }
                    .onChange(of: query) { _ in
                        index = 0
                        list = results()
                    }
                    .onExitCommand { close() }
                    .onKeyPressCompat(up: { index = list.isEmpty ? 0 : (index + list.count - 1) % list.count },
                                      down: { index = list.isEmpty ? 0 : (index + 1) % list.count })
                Hairline()
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        if list.isEmpty { Text("No matches").foregroundColor(pal.muted).padding(10) }
                        ForEach(Array(list.enumerated()), id: \.element.id) { i, e in
                            HStack(spacing: 8) {
                                Text(e.label).lineLimit(1)
                                Spacer(minLength: 12)
                                Text(e.hint).font(typo.small).foregroundColor(pal.muted).lineLimit(1)
                            }
                            .padding(.horizontal, 10).padding(.vertical, 4)
                            .background(i == index ? pal.sel : .clear)
                            .contentShape(Rectangle())
                            .onTapGesture { index = i; choose(list) }
                        }
                    }
                }
                .frame(maxHeight: 360)
            }
            .frame(width: 560)
            .background(RoundedRectangle(cornerRadius: radius).fill(pal.raised))
            .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.borderStrong, lineWidth: 1))
            .padding(.top, 60)
        }
        .onAppear {
            focused = true
            commands = model.slashCommands()
            list = results()
        }
    }

    private func choose(_ list: [Entry]) {
        guard index < list.count else { return }
        let e = list[index]
        close()
        e.run()
    }

    private func close() { model.paletteOpen = false }
}

extension View {
    /// Up/Down handling for a focused text field (NSEvent monitor, so it
    /// works on every macOS version this builds for).
    func onKeyPressCompat(up: @escaping () -> Void, down: @escaping () -> Void) -> some View {
        modifier(KeyMonitor(up: up, down: down))
    }
}

private struct KeyMonitor: ViewModifier {
    var up: () -> Void
    var down: () -> Void
    @State private var monitor: Any?
    func body(content: Content) -> some View {
        content
            .onAppear {
                monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { e in
                    switch e.keyCode {
                    case 126: up(); return nil
                    case 125: down(); return nil
                    default: return e
                    }
                }
            }
            .onDisappear { if let m = monitor { NSEvent.removeMonitor(m); monitor = nil } }
    }
}
