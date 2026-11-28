import AppKit
import Combine
import SwiftUI

/// Everything the views read and every action they can take. Owns the engine
/// and republishes its snapshot; heavy data (transcript rows, the member
/// list, the channel list, the pack table) is fetched only when the
/// snapshot's revision for it moves.
@MainActor
final class AppModel: ObservableObject {
    @Published private(set) var snap: Snapshot
    @Published private(set) var transcript = TranscriptData(rows: [])
    @Published private(set) var users = UsersData(users: [])
    @Published private(set) var listData = ListData(rows: [], total: 0, all: 0)
    @Published private(set) var packData = PackData(rows: [], total: 0, all: 0, tracking: false)
    @Published var input = ""
    @Published var paletteOpen = false
    @Published var settingsTab = "Appearance"
    @Published var transcriptLimit = 400
    /// Moves whenever the input should be re-focused (menu shortcuts, nick clicks).
    @Published var focusToken = 0

    // XDCC browser view state (the engine only filters/sorts on request).
    @Published var xdccFilter = ""
    @Published var xdccNetwork = ""
    @Published var xdccSort = "lastSeen"
    @Published var xdccAsc = false

    /// What the menu bar shows, kept apart from the rest so busy channels
    /// don't rebuild the menus (and close an open submenu) on every line.
    let menuState = MenuState()

    private let bridge: EngineBridge
    private var timer: Timer?
    private let relay = WakeRelay()
    private var lastTick = Date.distantPast
    /// Shut down: the engine is no longer ours to call.
    private var down = false
    private var utcOffset = TimeZone.current.secondsFromGMT()
    /// A tick the engine asked for (`repaintAfterMs`) is already queued.
    private var hintScheduled = false

    private var transcriptKey = ""
    private var usersKey = ""
    private var listKey = ""
    private var listViewKey = ""
    private var listFetchedAt = Date.distantPast
    private var packKey = ""
    private var packViewKey = ""
    private var packFetchedAt = Date.distantPast
    private var runToggles = 0

    init() {
        Fonts.registerBundled()
        let relay = self.relay
        let bridge = EngineBridge(wake: { relay.wake() })
        self.bridge = bridge
        Self.pushSystem(to: bridge)
        guard let first: Snapshot = bridge.call("tick") else {
            fatalError("the engine returned no snapshot")
        }
        snap = first
        menuState.update(from: first)
        relay.target = self
        refreshHeavy()
        // A slow heartbeat for clocks the engine has no wake for (lag,
        // reconnect countdowns); everything else arrives as a wake or a
        // `repaintAfterMs` hint.
        timer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
        NotificationCenter.default.addObserver(
            forName: NSLocale.currentLocaleDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.systemChanged() } }
    }

    private static func pushSystem(to bridge: EngineBridge) {
        let dark = NSApplication.shared.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        bridge.send("set_system", [
            "dark": dark,
            "utcOffset": TimeZone.current.secondsFromGMT(),
        ])
    }

    /// The OS appearance or time zone changed.
    func systemChanged() {
        Self.pushSystem(to: bridge)
        tick()
    }

    // MARK: ticking

    func tick() {
        guard !down else { return }
        lastTick = Date()
        // daylight saving changes the offset without a time-zone change
        // notification, so recheck it on every tick (a cheap local read)
        let offset = TimeZone.current.secondsFromGMT()
        if offset != utcOffset {
            utcOffset = offset
            Self.pushSystem(to: bridge)
        }
        guard let next: Snapshot = bridge.call("tick") else { return }
        if next.attention, !NSApp.isActive {
            NSApp.requestUserAttention(.informationalRequest)
        }
        if next != snap {
            snap = next
            menuState.update(from: next)
        }
        if next.composer.focus { focusToken += 1 }
        refreshHeavy()
        scheduleHint(next)
    }

    /// One more tick soon, so a throttled refresh isn't left stale.
    private func scheduleRetick(after delay: Double) {
        guard !hintScheduled else { return }
        hintScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
            MainActor.assumeIsolated {
                self?.hintScheduled = false
                self?.tick()
            }
        }
    }

    /// Ticks again when the engine asked to (a debounced save, a
    /// reconnect), and every 100 ms while a toast fades.
    private func scheduleHint(_ s: Snapshot) {
        var delay = s.repaintAfterMs.map { Double($0) / 1000 }
        // only toasts that fade need frames; an error notice stays until dismissed
        if s.toasts.contains(where: { $0.opacity < 1 || ($0.k == "notice" && $0.tone == "info") || $0.k == "tls" }) {
            delay = min(delay ?? 0.1, 0.1)
        }
        guard let delay, !hintScheduled, delay < 1 else { return }
        hintScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + max(delay, 0.016)) { [weak self] in
            MainActor.assumeIsolated {
                self?.hintScheduled = false
                self?.tick()
            }
        }
    }

    /// Re-fetch whichever heavy blocks the active tab shows, when stale.
    private func refreshHeavy() {
        let tab = snap.active
        let prefs = snap.prefs
        if tab.hasTranscript {
            // anything that restyles every row; the offset moves every
            // timestamp (DST), the day keeps "Today"/"Yesterday" right
            let day = Int((Date().timeIntervalSince1970 + Double(utcOffset)) / 86_400)
            let base = "\(tab.json)|\(snap.unreadMark ?? 0)|\(prefs.density)|\(prefs.timeDisplay)|\(snap.palette.variant)|\(runToggles)|\(transcriptLimit)|\(utcOffset)|\(day)"
            let key = "\(base)|\(snap.transcriptRev ?? 0)|\(snap.transcriptDropped ?? 0)"
            if key != transcriptKey {
                let incremental = transcriptKey.hasPrefix(base + "|") && !transcript.rows.isEmpty
                transcriptKey = key
                fetchTranscript(tab, incremental: incremental)
            }
        } else if transcriptKey != "" {
            transcriptKey = ""
            transcript = TranscriptData(rows: [])
        }

        if tab.k == "channel", let s = tab.s, let c = tab.c {
            let key = "\(s).\(c).\(snap.detail.usersGen ?? 0)"
            if key != usersKey {
                usersKey = key
                if let u: UsersData = bridge.call("users", ["s": s, "c": c]) { users = u }
            }
        }

        if tab.k == "channelList", let s = tab.s {
            let d = snap.detail
            let view = "\(s).\(d.filter ?? "").\(d.sort ?? "").\(d.asc ?? false)"
            let key = "\(view).\(d.listRev ?? 0)"
            // a /LIST streams in tens of thousands of rows; while it does,
            // refetch at most twice a second (a filter/sort change is instant)
            let throttled = view == listViewKey && Date().timeIntervalSince(listFetchedAt) < 0.5
            if key != listKey, !throttled {
                if view != listViewKey { listLimit = Self.page }
                listKey = key
                listViewKey = view
                listFetchedAt = Date()
                if let l: ListData = bridge.call("channel_list", ["session": s, "limit": listLimit]) { listData = l }
            } else if key != listKey {
                scheduleRetick(after: 0.5)
            }
        }

        if tab.k == "xdcc" { refreshPacks() }
    }

    /// The transcript window. When only new messages arrived, asks for the
    /// rows from our last one on (it may have grown) and keeps the rest.
    private func fetchTranscript(_ tab: TabRef, incremental: Bool) {
        var args: [String: Any] = ["tab": tab.json, "limit": transcriptLimit]
        let after = incremental ? transcript.rows.last?.key : nil
        if let after { args["after"] = after }
        guard var t: TranscriptData = bridge.call("transcript", args) else { return }
        // the engine sends the whole window when rows we hold were rewritten
        if let after, t.full != true {
            let first = t.firstKey ?? 0
            let kept = transcript.rows.filter { $0.key >= first && $0.key < after }
            t.rows = kept + t.rows
        }
        transcript = t
    }

    /// The pack table; throttled, since busy bots move the revision constantly.
    func refreshPacks(force: Bool = false) {
        let key = "\(snap.detail.packRev ?? 0)|\(xdccFilter)|\(xdccNetwork)|\(xdccSort)|\(xdccAsc)"
        guard force || key != packKey else { return }
        let viewKey = "\(xdccFilter)|\(xdccNetwork)|\(xdccSort)|\(xdccAsc)"
        let changedView = viewKey != packViewKey
        if !force, !changedView, Date().timeIntervalSince(packFetchedAt) < 0.5 { return }
        packKey = key
        packViewKey = viewKey
        packFetchedAt = Date()
        if changedView { packLimit = Self.page }
        if let p: PackData = bridge.call("xdcc_view", [
            "filter": xdccFilter, "network": xdccNetwork, "sort": xdccSort, "asc": xdccAsc, "limit": packLimit,
        ]) { packData = p }
    }

    /// Rows per page of the channel list and pack table: they can run to
    /// tens of thousands, so only what has been scrolled to is fetched.
    static let page = 1500
    private var packLimit = AppModel.page
    private var listLimit = AppModel.page

    /// The table's last row came into view: fetch the next page.
    func morePacks() {
        guard packData.rows.count < packData.total else { return }
        packLimit += Self.page
        refreshPacks(force: true)
    }

    func moreChannels() {
        guard listData.rows.count < listData.total, let s = snap.active.s else { return }
        listLimit += Self.page
        if let l: ListData = bridge.call("channel_list", ["session": s, "limit": listLimit]) { listData = l }
    }

    // MARK: derived

    var pal: PaletteColors { snap.palette }

    func session(_ id: UInt64?) -> SessionInfo? {
        guard let id else { return nil }
        return snap.sessions.first { $0.id == id }
    }

    /// The network the channel column / classic tree is scoped to.
    var scopedSession: SessionInfo? {
        let tab = snap.active
        if let s = session(tab.session) { return s }
        if tab.k == "dccChat", let d = tab.d,
           let s = snap.sessions.first(where: { $0.dccChats.contains { $0.id == d } }) { return s }
        return snap.sessions.first { $0.visible }
    }

    var activeSession: SessionInfo? { Self.activeSession(in: snap) }

    static func activeSession(in snap: Snapshot) -> SessionInfo? {
        if let id = snap.active.session, let s = snap.sessions.first(where: { $0.id == id }) { return s }
        return snap.sessions.first
    }

    func unread(_ tab: TabRef) -> Int {
        switch tab.k {
        case "dcc": return snap.dcc.offers.count + snap.dcc.active
        default: return 0
        }
    }

    // MARK: actions

    func activate(_ tab: TabRef) {
        bridge.send("activate", ["tab": tab.json])
        transcriptLimit = 400
        tick()
    }

    func closeTab(_ tab: TabRef) {
        bridge.send("close_tab", ["tab": tab.json])
        tick()
    }

    func rejoinChannel(_ tab: TabRef) {
        bridge.send("rejoin_channel", ["tab": tab.json])
        tick()
    }

    func menu(_ action: String, _ extra: [String: Any] = [:]) {
        var a = extra
        a["action"] = action
        bridge.send("menu", a)
        tick()
    }

    func closeModal(_ name: String) {
        bridge.send("close_modal", ["name": name])
        tick()
    }

    func submit() {
        let text = input
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        input = ""
        bridge.send("submit", ["text": text])
        transcriptLimit = max(transcriptLimit, 400)
        tick()
    }

    /// Only the completion popup depends on the text, and the reply carries
    /// it, so no full tick per keystroke.
    func inputChanged(_ text: String) {
        struct Reply: Decodable { var cmdMatches: [CmdMatch]; var cmdIndex: Int }
        guard let r: Reply = bridge.call("input_changed", ["text": text]) else { return }
        if r.cmdMatches != snap.composer.cmdMatches || r.cmdIndex != snap.composer.cmdIndex {
            snap.composer.cmdMatches = r.cmdMatches
            snap.composer.cmdIndex = r.cmdIndex
        }
    }

    func cmdMove(back: Bool) { bridge.send("cmd_move", ["back": back]); tick() }

    func cmdAccept(index: Int? = nil) {
        var a: [String: Any] = [:]
        if let index { a["index"] = index }
        if let r = bridge.send("cmd_accept", a), let t = r["text"] as? String { input = t }
        tick()
        focusToken += 1
    }

    func cmdDismiss() { bridge.send("cmd_dismiss", ["text": input]); tick() }

    func tabComplete(back: Bool) {
        if let r = bridge.send("tab_complete", ["text": input, "back": back]), let t = r["text"] as? String {
            input = t
        }
    }

    func history(_ dir: String, index: Int? = nil) {
        var a: [String: Any] = ["dir": dir, "text": input]
        if let index { a["index"] = index }
        if let r = bridge.send("history", a), let t = r["text"] as? String { input = t }
    }

    func prefill(_ text: String) {
        if let r = bridge.send("prefill", ["text": text]), let t = r["text"] as? String { input = t }
        focusToken += 1
    }

    func insertNick(_ nick: String) {
        if let r = bridge.send("insert_nick", ["text": input, "nick": nick]), let t = r["text"] as? String {
            input = t
        }
        focusToken += 1
    }

    func toggleRun(_ abs: UInt64) {
        bridge.send("toggle_run", ["tab": snap.active.json, "abs": abs])
        runToggles += 1
        refreshHeavy()
    }

    func loadEarlier() {
        transcriptLimit += 500
        refreshHeavy()
    }

    func join(_ channel: String) { bridge.send("join", ["name": channel]); tick() }

    func userAction(_ type: String, nick: String, extra: [String: Any] = [:]) {
        guard let s = snap.active.s else { return }
        var a = extra
        a["s"] = s
        a["type"] = type
        a["nick"] = nick
        if a["channel"] == nil, let name = snap.detail.name { a["channel"] = name }
        bridge.send("user_action", a)
        tick()
        if type == "notice" { focusToken += 1 }
    }

    func dismiss(_ what: String) { bridge.send("dismiss", ["what": what]); tick() }

    func invite(session: UInt64, index: Int, accept: Bool) {
        bridge.send("invite", ["session": session, "index": index, "accept": accept]); tick()
    }

    func channelListSet(session: UInt64, filter: String? = nil, sort: String? = nil, asc: Bool? = nil) {
        var a: [String: Any] = ["session": session]
        if let filter { a["filter"] = filter }
        if let sort { a["sort"] = sort }
        if let asc { a["asc"] = asc }
        bridge.send("channel_list_set", a)
        tick()
    }

    /// By identity, not table position: the engine reorders its pack list
    /// as it evicts old packs, so a position can name another pack by now.
    func requestPack(_ p: PackRow) {
        bridge.send("xdcc_request", ["server": p.server, "bot": p.bot, "pack": p.pack])
        tick()
    }
    func confirmRedownload(_ yes: Bool) { bridge.send("confirm_redownload", ["yes": yes]); tick() }
    func confirmXdccJoin(_ yes: Bool) { bridge.send("confirm_xdcc_join", ["yes": yes]); tick() }

    func dccOp(_ op: String, id: UInt64 = 0) { bridge.send("dcc", ["op": op, "id": id]); tick() }

    func dismissNotice(_ id: UInt64) { bridge.send("dismiss_notice", ["id": id]); tick() }
    func dismissAlert(_ session: UInt64) { bridge.send("dismiss_alert", ["session": session]); tick() }
    func reconnectNow(_ session: UInt64) { bridge.send("reconnect_now", ["session": session]); tick() }
    func nickservOpen(_ session: UInt64) { bridge.send("nickserv_open", ["session": session]); tick() }
    func nickservSubmit(register: Bool, account: String, password: String, email: String) {
        bridge.send("nickserv_submit", ["register": register, "account": account, "password": password, "email": email])
        tick()
    }
    func nickservVerify(_ code: String) { bridge.send("nickserv_verify", ["code": code]); tick() }
    func nickservSaveAnyway() { bridge.send("nickserv_save"); tick() }
    func nickservBack() { bridge.send("nickserv_back"); tick() }
    func nickservClose() { bridge.send("nickserv_close"); tick() }
    func disconnectSession(_ session: UInt64) { bridge.send("disconnect_session", ["session": session]); tick() }

    func rejoinSet(session: UInt64, index: Int, on: Bool) {
        bridge.send("rejoin_set", ["session": session, "index": index, "on": on]); tick()
    }
    func rejoinAnswer(session: UInt64, rejoin: Bool) {
        bridge.send("rejoin_answer", ["session": session, "rejoin": rejoin]); tick()
    }

    func identityEdit(_ i: IdentityInfo) {
        bridge.send("identity_edit", ["nick": i.nick, "username": i.username, "realname": i.realname,
                                      "password": i.password, "account": i.account])
    }
    func identitySave(_ i: IdentityInfo) {
        bridge.send("identity_save", ["nick": i.nick, "username": i.username, "realname": i.realname,
                                      "password": i.password, "account": i.account])
        tick()
    }

    func serverSelect(_ i: Int) { bridge.send("server_select", ["index": i]); tick() }
    func serverChip(_ i: Int) { bridge.send("server_chip", ["index": i]); tick() }
    func serverConnectSelected() { bridge.send("server_connect_selected"); tick() }
    func serverBeginEdit(index: Int?) {
        if let index { bridge.send("server_begin_edit", ["index": index]) }
        else { bridge.send("server_begin_edit") }
        tick()
    }
    func serverEditSet(_ s: SavedServer) { bridge.send("server_edit_set", ["entry": s.entryJSON]) }
    func serverApply() -> Bool {
        let ok = (bridge.send("server_apply")?["ok"] as? Bool) ?? false
        tick()
        return ok
    }
    func serverCancel() { bridge.send("server_cancel"); tick() }
    func serverRemoveAsk(_ on: Bool) { bridge.send("server_remove_ask", ["on": on]); tick() }
    func serverRemoveConfirm() { bridge.send("server_remove_confirm"); tick() }
    func presetsAsk(_ on: Bool) { bridge.send("presets_ask", ["on": on]); tick() }
    func presetsConfirm() { bridge.send("presets_confirm"); tick() }
    func presetNames() -> [String] { bridge.call("presets_names") ?? [] }
    func quickToggle() { bridge.send("quick_toggle"); tick() }
    func quickParse(_ text: String) -> QuickAddress? { bridge.call("quick_parse", ["text": text]) }
    func quickConnect(_ text: String) { bridge.send("quick_connect", ["text": text]); tick() }
    func dccInfo() -> DccInfo? { bridge.call("dcc_info") }

    func setPref(_ key: String, _ value: Any) {
        bridge.send("set_pref", ["key": key, "value": value])
        tick()
    }

    func slashCommands() -> [CmdMatch] { bridge.call("slash_commands") ?? [] }

    func xdccSearch(_ filter: String) -> PackData? {
        bridge.call("xdcc_view", ["filter": filter, "network": "", "sort": "lastSeen", "asc": false, "limit": 8])
    }

    /// Stops all ticking, then shuts the engine down off the main thread
    /// and calls `done` on it. Every bridge call after this is a no-op.
    func shutdown(done: @escaping () -> Void) {
        timer?.invalidate()
        down = true
        relay.target = nil
        bridge.shutdown(then: done)
    }
}

/// Hands engine wakes (from any thread) to the main queue, posting at most
/// one tick at a time however many wakes arrive meanwhile.
final class WakeRelay: @unchecked Sendable {
    private let lock = NSLock()
    private var pending = false
    /// Read and written on the main thread only.
    @MainActor weak var target: AppModel?

    func wake() {
        lock.lock()
        let post = !pending
        pending = true
        lock.unlock()
        guard post else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.016) { [self] in
            lock.lock()
            pending = false
            lock.unlock()
            MainActor.assumeIsolated { target?.tick() }
        }
    }
}
