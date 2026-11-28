import AppKit
import SwiftUI

// MARK: - Transfers

private enum Phase: Int, CaseIterable {
    case active, done, failed

    init(_ status: String) {
        switch status {
        case "waiting", "connecting", "active": self = .active
        case "done": self = .done
        default: self = .failed
        }
    }

    var section: String { ["In progress", "Received", "Failed"][rawValue] }
    var chip: String { ["Active", "Done", "Failed"][rawValue] }
    func color(_ pal: Pal) -> Color { [pal.accent, pal.success, pal.danger][rawValue] }
}

private func fileType(_ name: String) -> String {
    guard let dot = name.lastIndex(of: "."), dot != name.startIndex else { return "FILE" }
    let ext = String(name[name.index(after: dot)...].filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.prefix(4))
    return ext.isEmpty ? "FILE" : ext.uppercased()
}

struct TransfersTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo

    var body: some View {
        let dcc = model.snap.dcc
        let list = dcc.transfers.reversed()
        let groups = Phase.allCases.map { p in list.filter { Phase($0.status) == p } }
        VStack(spacing: 0) {
            VStack(spacing: 8) {
                HeaderBox {
                    HStack(spacing: 8) {
                        Text("Transfers").font(typo.strong)
                        Text("\(dcc.transfers.count) total").font(typo.small).foregroundColor(pal.muted)
                        Spacer()
                        if !dcc.transfers.isEmpty {
                            ForEach(Phase.allCases, id: \.rawValue) { p in
                                StatusChipView(color: p.color(pal), label: p.chip, count: groups[p.rawValue].count)
                                    .help("\(groups[p.rawValue].count) \(p.section.lowercased())")
                            }
                        }
                    }
                }
                ForEach(dcc.offers) { o in offerRow(o) }
                if !dcc.offers.isEmpty { Hairline() }
            }
            .padding(.horizontal, 8).padding(.top, 8)

            if dcc.transfers.isEmpty {
                Text("No transfers yet.").foregroundColor(pal.muted).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 2) {
                        ForEach(Phase.allCases, id: \.rawValue) { p in
                            let rows = groups[p.rawValue]
                            if !rows.isEmpty {
                                SectionDivider(title: p.section).padding(.top, 10).padding(.bottom, 4)
                                ForEach(rows) { t in TransferRow(t: t, phase: p) }
                            }
                        }
                    }
                    .padding(.horizontal, 8).padding(.bottom, 6)
                }
            }

            Hairline()
            HStack(spacing: 8) {
                Button("Clear finished") { model.dccOp("clear") }.buttonStyle(GhostButtonStyle())
                Button("Open Download Location") {
                    NSWorkspace.shared.open(URL(fileURLWithPath: dcc.downloadDir))
                }.buttonStyle(GhostButtonStyle())
                Text("Saved to \(dcc.downloadDir)").font(typo.small).foregroundColor(pal.faint)
                    .lineLimit(1).truncationMode(.middle).help(dcc.downloadDir)
                Spacer()
            }
            .padding(.horizontal, 10).padding(.vertical, 8)
            .background(pal.surface)
        }
    }

    private func offerRow(_ o: Offer) -> some View {
        var what = o.kind == "chat" ? "wants a DCC chat" : "wants to send you \(o.filename) (\(o.sizeText))"
        what += o.address == "passive" ? " (passive)" : " from \(o.address)"
        return HStack(spacing: 8) {
            Text(o.peer).font(typo.strong)
            Text(what).foregroundColor(pal.muted).lineLimit(1)
            if o.local {
                Text("⚠ local address").foregroundColor(pal.warning)
                    .help("This offer points at this computer or your local network, not at the sender's internet address. Accepting connects there. Only accept if you expected it.")
            }
            Spacer()
            Button("Accept") { model.dccOp("accept", id: o.id) }.buttonStyle(PrimaryButtonStyle())
            Button("Decline") { model.dccOp("decline", id: o.id) }.buttonStyle(QuietDangerButtonStyle())
        }
    }
}

struct SectionDivider: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var title: String
    var body: some View {
        HStack(spacing: 8) {
            Text(title.uppercased()).font(typo.small).foregroundColor(pal.muted).tracking(0.6)
            Rectangle().fill(pal.border).frame(height: 1)
        }
        .padding(.horizontal, 4)
    }
}

struct StatusChipView: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var color: Color
    var label: String
    var count: Int
    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 6, height: 6)
            Text("\(count)").font(typo.small).foregroundColor(pal.text)
            Text(label).font(typo.small).foregroundColor(pal.muted)
        }
        .padding(.horizontal, 8).padding(.vertical, 2)
        .background(Capsule().fill(color.opacity(0.12)))
    }
}

private struct TransferRow: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var t: Transfer
    var phase: Phase

    var body: some View {
        Hover { hovered in
            let color = phase.color(pal)
            HStack(spacing: 12) {
                Text(fileType(t.filename)).font(.system(size: 9, weight: .bold)).foregroundColor(color)
                    .frame(width: 34, height: 34)
                    .background(RoundedRectangle(cornerRadius: 8).fill(color.opacity(0.14)))
                VStack(alignment: .leading, spacing: 2) {
                    Text(t.filename).lineLimit(1).truncationMode(.middle)
                    Text("\(t.peer) · \(t.sizeText)").font(typo.small).foregroundColor(pal.muted).lineLimit(1)
                }
                Spacer(minLength: 8)
                status(color)
                Button { model.dccOp("remove", id: t.id) } label: {
                    GlyphView(glyph: .cross, color: hovered ? pal.text : pal.muted).frame(width: 26, height: 26)
                }
                .buttonStyle(.plain).help("Remove from list")
            }
            .padding(.horizontal, 12)
            .frame(height: 56)
            .background(RoundedRectangle(cornerRadius: radius).fill(hovered ? pal.raised : .clear))
        }
    }

    @ViewBuilder private func status(_ color: Color) -> some View {
        switch phase {
        case .active:
            let frac = t.size > 0 ? min(1, Double(t.received) / Double(t.size)) : 0
            let left = t.rateText.isEmpty ? "\(Int(frac * 100))%" : "\(Int(frac * 100))% · \(t.rateText)"
            VStack(alignment: .trailing, spacing: 3) {
                HStack {
                    Text(t.status == "waiting" ? "Waiting…" : (t.status == "connecting" ? "Connecting…" : left))
                        .font(typo.small).foregroundColor(pal.muted)
                    Spacer()
                    if !t.etaText.isEmpty { Text("\(t.etaText) left").font(typo.small).foregroundColor(pal.muted) }
                }
                ProgressBar(fraction: frac, color: color)
            }
            .frame(width: 180)
            ActionPill(text: "Cancel", color: color) { model.dccOp("cancel", id: t.id) }
        case .done:
            StatusPill(glyph: .check, text: t.send ? "Sent" : "Received", color: color)
        case .failed:
            if t.retryable { ActionPill(text: "Retry", color: pal.accent) { model.dccOp("retry", id: t.id) } }
            if t.status == "canceled" {
                StatusPill(glyph: .cross, text: "Canceled", color: color)
            } else {
                StatusPill(glyph: .cross, text: t.error.map { String($0.prefix(60)) } ?? "Failed", color: color)
                    .help(t.error ?? "Failed")
            }
        }
    }
}

struct ProgressBar: View {
    @Environment(\.pal) var pal
    var fraction: Double
    var color: Color
    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(pal.well)
                Capsule().fill(color).frame(width: max(4, g.size.width * fraction))
            }
        }
        .frame(height: 5)
    }
}

struct StatusPill: View {
    @Environment(\.typo) var typo
    var glyph: Glyph
    var text: String
    var color: Color
    var body: some View {
        HStack(spacing: 6) {
            GlyphView(glyph: glyph, color: color).frame(width: 13, height: 13)
            Text(text).font(typo.small).foregroundColor(color).lineLimit(1)
        }
        .padding(.horizontal, 10).padding(.vertical, 4)
        .frame(maxWidth: 280)
        .background(Capsule().fill(color.opacity(0.12)))
    }
}

struct ActionPill: View {
    @Environment(\.typo) var typo
    var text: String
    var color: Color
    var action: () -> Void
    var body: some View {
        Hover { hovered in
            Button(action: action) {
                Text(text).font(typo.small).foregroundColor(color)
                    .padding(.horizontal, 14).padding(.vertical, 6)
                    .background(Capsule().fill(color.opacity(hovered ? 0.22 : 0.12)))
            }
            .buttonStyle(.plain)
        }
    }
}

// MARK: - XDCC browser

struct XdccTab: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    /// By identity: table positions shift as the engine evicts old packs.
    @State private var selected: String?

    var body: some View {
        let d = model.snap.detail
        let data = model.packData
        VStack(spacing: 4) {
            HeaderBox {
                HStack(spacing: 8) {
                    Text("XDCC Browser").font(typo.strong)
                    Rectangle().fill(pal.border).frame(width: 1, height: 16)
                    Text("Filter:")
                    TextField("filename, bot, channel…", text: $model.xdccFilter)
                        .textFieldStyle(.plain).padding(.horizontal, 8).padding(.vertical, 3)
                        .background(RoundedRectangle(cornerRadius: radius).fill(pal.well))
                        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
                        .frame(width: 220)
                    Menu {
                        Button("All networks") { model.xdccNetwork = "" }
                        ForEach(d.networks ?? [], id: \.self) { n in Button(n) { model.xdccNetwork = n } }
                    } label: { Text(model.xdccNetwork.isEmpty ? "All networks" : model.xdccNetwork) }
                        .menuStyle(.borderlessButton).fixedSize()
                    Spacer()
                    Text("\(data.total) / \(d.packCount ?? 0) packs").foregroundColor(pal.muted)
                }
            }
            if (d.packCount ?? 0) == 0 {
                Text("No XDCC packs seen yet — join an XDCC channel and packs will appear here.")
                    .foregroundColor(pal.muted).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Text("Double-click a pack, or right-click for Download, to request it.")
                    .font(typo.small).foregroundColor(pal.muted).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 4)
                let cols = columns(data.tracking)
                HStack(spacing: 8) {
                    ForEach(cols, id: \.title) { c in headerCell(c) }
                }
                .padding(.horizontal, 6).frame(height: 20)
                Hairline()
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(data.rows.enumerated()), id: \.element.id) { n, r in
                            if n == data.rows.count - 1 { Color.clear.frame(height: 0).onAppear { model.morePacks() } }
                            HStack(spacing: 8) {
                                ForEach(cols, id: \.title) { c in cell(c, r) }
                            }
                            .padding(.horizontal, 6).padding(.vertical, 2)
                            .background(selected == r.key ? pal.sel : (n % 2 == 1 ? pal.raised.opacity(0.5) : .clear))
                            .contentShape(Rectangle())
                            .onTapGesture(count: 2) { model.requestPack(r) }
                            .onTapGesture { selected = r.key }
                            .contextMenu { Button("Download") { selected = r.key; model.requestPack(r) } }
                        }
                    }
                }
            }
        }
        .padding(8)
        .onChange(of: model.xdccFilter) { _ in model.refreshPacks(force: true) }
        .onChange(of: model.xdccNetwork) { _ in model.refreshPacks(force: true) }
        .onAppear { model.refreshPacks(force: true) }
    }

    struct Col { var title: String; var sort: String?; var width: CGFloat?; var key: String }

    private func columns(_ tracking: Bool) -> [Col] {
        var c: [Col] = []
        if tracking { c.append(Col(title: " ", sort: nil, width: 24, key: "dl")) }
        c += [
            Col(title: "Filename", sort: "filename", width: nil, key: "filename"),
            Col(title: "Pack", sort: "pack", width: 60, key: "pack"),
            Col(title: "Size", sort: "size", width: 70, key: "size"),
            Col(title: "DLs", sort: "gets", width: 50, key: "gets"),
            Col(title: "Age", sort: "age", width: 70, key: "age"),
            Col(title: "Last Seen", sort: "lastSeen", width: 100, key: "lastSeen"),
            Col(title: "Server", sort: "server", width: 100, key: "network"),
            Col(title: "Channel", sort: "channel", width: 110, key: "channel"),
            Col(title: "Bot", sort: "bot", width: 110, key: "bot"),
        ]
        return c
    }

    private func headerCell(_ c: Col) -> some View {
        let active = c.sort == model.xdccSort
        return Button {
            guard let s = c.sort else { return }
            if model.xdccSort == s { model.xdccAsc.toggle() }
            else {
                model.xdccSort = s
                model.xdccAsc = ["filename", "server", "channel", "bot"].contains(s)
            }
            model.refreshPacks(force: true)
        } label: {
            Text(c.title + (active ? (model.xdccAsc ? " ▲" : " ▼") : "")).foregroundColor(active ? pal.text : pal.muted)
                .frame(width: c.width, alignment: .leading)
                .frame(maxWidth: c.width == nil ? .infinity : nil, alignment: .leading)
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder private func cell(_ c: Col, _ r: PackRow) -> some View {
        switch c.key {
        case "dl":
            Group {
                if r.downloaded { GlyphView(glyph: .check, color: pal.success).frame(width: 16, height: 16).help("Already downloaded") }
                else { Color.clear.frame(width: 16, height: 16) }
            }.frame(width: 24)
        default:
            let text: String = {
                switch c.key {
                case "filename": return r.filename
                case "pack": return "#\(r.pack)"
                case "size": return r.size.trimmingCharacters(in: .whitespaces)
                case "gets": return "\(r.gets)x"
                case "age": return r.age
                case "lastSeen": return r.lastSeen
                case "network": return r.network
                case "channel": return r.channel
                default: return r.bot
                }
            }()
            Text(text).lineLimit(1).truncationMode(.tail)
                .frame(width: c.width, alignment: .leading)
                .frame(maxWidth: c.width == nil ? .infinity : nil, alignment: .leading)
        }
    }
}
