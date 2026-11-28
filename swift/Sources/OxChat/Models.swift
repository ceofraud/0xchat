import Foundation

// Everything below mirrors the JSON the Rust facade emits
// (crates/ffi/src/snapshot.rs and calls.rs).

struct TabRef: Codable, Hashable {
    var k: String
    var s: UInt64? = nil
    var c: UInt64? = nil
    var d: UInt64? = nil

    static let connect = TabRef(k: "connect")
    static let dcc = TabRef(k: "dcc")
    static let xdcc = TabRef(k: "xdcc")
    static func server(_ s: UInt64) -> TabRef { TabRef(k: "server", s: s) }
    static func channelList(_ s: UInt64) -> TabRef { TabRef(k: "channelList", s: s) }
    static func motd(_ s: UInt64) -> TabRef { TabRef(k: "motd", s: s) }
    static func channel(_ s: UInt64, _ c: UInt64) -> TabRef { TabRef(k: "channel", s: s, c: c) }
    static func privateChat(_ s: UInt64, _ d: UInt64) -> TabRef { TabRef(k: "private", s: s, d: d) }
    static func dccChat(_ d: UInt64) -> TabRef { TabRef(k: "dccChat", d: d) }

    /// The session a tab belongs to, if any.
    var session: UInt64? {
        switch k {
        case "server", "channelList", "motd", "channel", "private": return s
        default: return nil
        }
    }

    var json: [String: Any] {
        var o: [String: Any] = ["k": k]
        if let s { o["s"] = s }
        if let c { o["c"] = c }
        if let d { o["d"] = d }
        return o
    }

    var hasTranscript: Bool { ["server", "channel", "private", "dccChat"].contains(k) }
}

struct PaletteColors: Decodable, Equatable {
    var variant: String
    var dark: Bool
    var systemAccent: Bool
    var bg, surface, raised, sel, well, border, borderStrong: String
    var text, textMuted, textFaint, accent, onAccent, success, warning, danger: String
}

struct FontPref: Decodable, Equatable {
    var family: String
    var bold: Bool
    var italic: Bool
}

struct Prefs: Decodable, Equatable {
    var navStyle: String
    var themeMode: String
    var darkTheme: String
    var accentMode: String
    var density: String
    var timeDisplay: String
    var motdDisplay: String
    var showPings: Bool
    var sidebarOpen: Bool
    var showUsers: Bool
    var saveChannelHistory: Bool
    var channelHistoryLines: Int
    var autoRejoin: Bool
    var uiFont: FontPref?
    var uiFontSize: Double
    var chatFont: FontPref?
    var chatFontSize: Double
    var downloadDir: String
    var dccAutoAccept: Bool
    var trackDownloads: Bool
    var saveXdccPacks: Bool
    var xdccCleanup: Bool
    var xdccCleanupAfter: Int
    /// "hours" or "days".
    var xdccCleanupUnit: String
    var dccAddress: String
    var dccPorts: String
    var autoReconnect: Bool
}

struct ChannelInfo: Decodable, Equatable, Identifiable {
    var id: UInt64
    var name: String
    var activity: String
    var unread: Int
    var users: Int
}

struct DmInfo: Decodable, Equatable, Identifiable {
    var id: UInt64
    var nick: String
    var activity: String
    var unread: Int
}

struct DccChatInfo: Decodable, Equatable, Identifiable {
    var id: UInt64
    var peer: String
    var unread: Int
}

struct SessionInfo: Decodable, Equatable, Identifiable {
    var id: UInt64
    var label: String
    var host: String
    var port: String
    var tls: Bool
    var tlsBadge: String
    var tlsUnverified: Bool
    var state: String
    var statusColor: String
    var statusError: Bool
    var connected: Bool
    var connecting: Bool
    var registered: Bool
    var reconnecting: Bool
    var visible: Bool
    var nick: String
    var modes: String
    var away: Bool
    var lagMs: UInt64?
    var activity: String
    var unread: Int
    var anyUnread: Bool
    var anyMention: Bool
    var channels: [ChannelInfo]
    var dms: [DmInfo]
    var dccChats: [DccChatInfo]
    var channelListOpen: Bool
    var motdOpen: Bool
    var status: String
    var tint: String
}

struct Run: Decodable, Equatable {
    var t: String
    var c: String
    var bg: String?
    var b: Bool?
    var i: Bool?
    var u: Bool?
}

struct Span: Decodable, Equatable {
    var start: Int
    var len: Int
    var name: String
}

struct WhoisInfo: Decodable, Equatable {
    var nick: String
    var user: String
    var host: String
    var realname: [Run]
    var server: String
    var serverInfo: String
    var channels: String
    var idleSecs: UInt64?
    var away: String?
    var `operator`: Bool
}

struct WhoRow: Decodable, Equatable {
    var nick: String
    var userhost: String
    var server: String
    var flags: String
    var realname: [Run]
}

struct WhoInfo: Decodable, Equatable {
    var dropped: Int
    var rows: [WhoRow]
}

struct Invite: Decodable, Equatable {
    var from: String
    var channel: String
}

/// The per-tab extras. Every field is optional: which ones are present
/// depends on the active tab.
struct Detail: Decodable, Equatable {
    var whois: WhoisInfo?
    var whowas: WhoisInfo?
    var who: WhoInfo?
    var motd: [[Run]]?
    var invites: [Invite]?
    var name: String?
    var modes: String?
    var created: String?
    var topic: String?
    var topicRuns: [Run]?
    var userCount: Int?
    var usersGen: UInt64?
    var nick: String?
    var listRev: UInt64?
    var listCount: Int?
    var listComplete: Bool?
    var filter: String?
    var sort: String?
    var asc: Bool?
    var peer: String?
    var chatState: String?
    var packRev: UInt64?
    var packCount: Int?
    var networks: [String]?
}

struct Transfer: Decodable, Equatable, Identifiable {
    var id: UInt64
    var peer: String
    var filename: String
    var path: String
    var size: UInt64
    var received: UInt64
    var status: String
    var error: String?
    var send: Bool
    var rate: Double
    var sizeText: String
    var rateText: String
    var etaText: String
    var retryable: Bool
}

struct Offer: Decodable, Equatable, Identifiable {
    var id: UInt64
    var peer: String
    var kind: String
    var filename: String
    var size: UInt64
    var sizeText: String
    var address: String
    var local: Bool
}

struct DccState: Decodable, Equatable {
    var transfers: [Transfer]
    var offers: [Offer]
    var active: Int
    var downloadDir: String
}

struct Toast: Decodable, Equatable, Identifiable {
    var k: String
    var id: String
    var tone: String
    var text: String
    var opacity: Double
    var noticeId: UInt64?
    var session: UInt64?
    var waiting: Bool?
    var action: String?
    var actionLabel: String?
}

struct CmdMatch: Decodable, Equatable {
    var name: String
    var usage: String
    var help: String
}

struct Budget: Decodable, Equatable {
    var used: Int
    var limit: Int
    var lines: Int
}

struct ComposerState: Decodable, Equatable {
    var budget: Budget?
    var cmdMatches: [CmdMatch]
    var cmdIndex: Int
    var focus: Bool
}

struct SavedServer: Codable, Equatable {
    var name: String
    var nick: String
    var username: String
    var realname: String
    var password: String
    var account: String
    var host: String
    var port: String
    var tls: Bool
    var require_valid_cert: Bool
    var auto_reconnect: Bool
    var auto_join: String
    var override_identity: Bool
    var auto_connect: Bool
    var nickserv_password: String
    var nickserv_account: String
    // present on the list copy only
    var connected: Bool? = nil
    var label: String? = nil

    /// The entry as the engine's `ServerEntry` (without the list-only keys).
    var entryJSON: [String: Any] {
        [
            "name": name, "nick": nick, "username": username, "realname": realname,
            "password": password, "account": account, "host": host, "port": port, "tls": tls,
            "require_valid_cert": require_valid_cert, "auto_reconnect": auto_reconnect,
            "auto_join": auto_join, "override_identity": override_identity,
            "auto_connect": auto_connect, "nickserv_password": nickserv_password,
            "nickserv_account": nickserv_account,
        ]
    }
}

struct IdentityInfo: Decodable, Equatable {
    var nick: String
    var username: String
    var realname: String
    var password: String
    var account: String
}

struct Modals: Decodable, Equatable {
    var identity: Bool
    var networks: Bool
    var prefs: Bool
    var about: Bool
}

/// The NickServ setup assistant, while open.
struct NickServSetupInfo: Decodable, Equatable {
    var session: UInt64
    /// Changes on every opening of the assistant.
    var opened: UInt64
    var server: String
    var connected: Bool
    var channel: String
    var nick: String
    var account: String
    /// form, waiting, verify, done or failed.
    var step: String
    var register: Bool
    var replies: [String]
    var saved: Bool
    var error: String?
}

struct FirstRun: Decodable, Equatable {
    var identityConfigured: Bool
    var hasServers: Bool
    var restore: Int
    var anyConnected: Bool
}

struct PendingRedownload: Decodable, Equatable {
    var filename: String
    var bot: String
    var pack: UInt32
}

/// A pack request held back because its channel isn't joined; `connected`
/// says whether its server is, or must be connected to first.
struct PendingXdccJoin: Decodable, Equatable {
    var channel: String
    var network: String
    var connected: Bool
}

struct RejoinChoice: Decodable, Equatable {
    var name: String
    var on: Bool
}

struct RejoinDialog: Decodable, Equatable, Identifiable {
    var session: UInt64
    var label: String
    var choices: [RejoinChoice]
    var id: UInt64 { session }
}

struct Snapshot: Decodable, Equatable {
    var palette: PaletteColors
    var prefs: Prefs
    var active: TabRef
    var appLevel: Bool
    var sessions: [SessionInfo]
    var dcc: DccState
    var dccOpen: Bool
    var xdccOpen: Bool
    var detail: Detail
    var transcriptRev: UInt64?
    var transcriptDropped: UInt64?
    var unreadMark: UInt64?
    var composer: ComposerState
    var toasts: [Toast]
    var nickservSetup: NickServSetupInfo?
    var servers: [SavedServer]
    var activeServer: Int?
    var serverEdit: SavedServer?
    var editingIndex: Int?
    var confirmRemoveServer: Bool
    var confirmXdccPresets: Bool
    var quickConnectOpen: Bool
    /// Only while the Identity dialog is open.
    var identity: IdentityInfo?
    var modals: Modals
    var firstRun: FirstRun
    var pendingRedownload: PendingRedownload?
    var pendingXdccJoin: PendingXdccJoin?
    var rejoin: [RejoinDialog]
    var attention: Bool
    var repaintAfterMs: UInt64?
    var version: String
    var build: String
    var status: String
    var settingsSaveError: String?
}

// ---- heavy data ----

struct TranscriptRow: Decodable, Equatable, Identifiable {
    var k: String
    var abs: UInt64
    var mention: Bool?
    var runs: [Run]?
    var head: [Run]?
    var nick: [Span]?
    var channels: [Span]?
    var label: String?
    var len: Int?
    /// Unique per row; `abs` isn't, since a divider shares it with the
    /// message below.
    var key: UInt64
    var id: UInt64 { key }
}

struct TranscriptData: Decodable, Equatable {
    var rows: [TranscriptRow]
    var total: UInt64?
    var dropped: UInt64?
    var more: Bool?
    var firstKey: UInt64? = nil
    /// The reply is the whole window, not just the rows from `after` on.
    var full: Bool? = nil
}

struct UsersData: Decodable, Equatable {
    var users: [UserEntry]
    var gen: UInt64?
    var nick: String? = nil
}

/// `[display, nick, allowed, away, account]`: `allowed` is a bit set of the
/// moderation items the engine permits on this member (see `ModItem` order
/// in calls.rs); `away` and `account` come from IRCv3 away-notify and
/// account-notify/extended-join.
struct UserEntry: Decodable, Equatable {
    var display: String
    var nick: String
    var allowed: Int
    var away = false
    var account: String?

    static let items = ["op", "deop", "voice", "devoice", "kick", "ban", "unban"]

    func allows(_ item: String) -> Bool {
        guard let i = Self.items.firstIndex(of: item) else { return false }
        return allowed & (1 << i) != 0
    }

    init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        display = try c.decode(String.self)
        nick = try c.decode(String.self)
        allowed = try c.decode(Int.self)
        away = try c.decodeIfPresent(Bool.self) ?? false
        account = try c.decodeIfPresent(String.self)
    }

    /// The nick-list tooltip, or nil when there is nothing to say.
    var tooltip: String? {
        switch (away, account) {
        case (false, nil): return nil
        case (true, nil): return "Away"
        case (false, let a?): return "Logged in as \(a)"
        case (true, let a?): return "Away · logged in as \(a)"
        }
    }
}

struct ListRow: Decodable, Equatable, Identifiable {
    var name: String
    var users: Int
    var modes: String
    var topic: String?
    var topicRuns: [Run]?
    var id: String { name }
}

struct ListData: Decodable, Equatable {
    var rows: [ListRow]
    var total: Int
    var all: Int
}

struct PackRow: Decodable, Equatable, Identifiable {
    var index: Int
    var pack: UInt32
    var filename: String
    var size: String
    var gets: UInt32
    var age: String
    var lastSeen: String
    var server: String
    var network: String
    var channel: String
    var bot: String
    var downloaded: Bool
    var id: Int { index }
    /// Stable identity of the pack, unlike `index`.
    var key: String { "\(server)\u{0}\(bot)\u{0}\(pack)" }
}

struct PackData: Decodable, Equatable {
    var rows: [PackRow]
    var total: Int
    var all: Int
    var tracking: Bool
}

struct QuickAddress: Decodable, Equatable {
    var host: String
    var port: Int
    var tls: Bool
}

struct DccInfo: Decodable {
    var ip: String
    var from: String
    var addressValid: Bool
    var portsValid: Bool
}
