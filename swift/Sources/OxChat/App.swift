import AppKit
import SwiftUI

@main
struct OxChatApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate

    var body: some Scene {
        WindowGroup("0xchat") {
            RootView()
                .environmentObject(delegate.model)
                .frame(minWidth: 760, minHeight: 480)
        }
        .defaultSize(width: 1100, height: 700)
        .windowToolbarStyle(.unifiedCompact)
        .commands { AppCommands(model: delegate.model, state: delegate.model.menuState) }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let model: AppModel
    private var appearanceObservation: NSKeyValueObservation?

    override init() {
        NSApplication.shared.setActivationPolicy(.regular)
        model = AppModel()
        super.init()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.activate(ignoringOtherApps: true)
        // KVO rather than AppleInterfaceThemeChangedNotification, which
        // arrives before the app's own appearance has changed
        appearanceObservation = NSApp.observe(\.effectiveAppearance) { [weak self] _, _ in
            DispatchQueue.main.async { MainActor.assumeIsolated { self?.model.systemChanged() } }
        }
        NotificationCenter.default.addObserver(
            forName: NSNotification.Name.NSSystemTimeZoneDidChange, object: nil, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.model.systemChanged() } }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        model.shutdown { NSApp.reply(toApplicationShouldTerminate: true) }
        return .terminateLater
    }
}

/// The native menu bar, matching the egui build's: 0xchat / File /
/// Connection / Actions / View.
///
/// It observes only `MenuState`: observing the whole model would rebuild the
/// menus on every incoming line, closing whatever submenu is open.
struct AppCommands: Commands {
    let model: AppModel
    @ObservedObject var state: MenuState

    var body: some Commands {
        CommandGroup(replacing: .appInfo) {
            Button("About 0xchat") { model.menu("about") }
        }
        CommandGroup(replacing: .appSettings) {
            Button("Settings…") { model.menu("prefs") }.keyboardShortcut(",", modifiers: .command)
        }
        CommandGroup(replacing: .newItem) {
            Button("Save Settings") { model.menu("save") }.keyboardShortcut("s", modifiers: .command)
        }
        CommandMenu("Connection") {
            Button("Connect Active Server") { model.menu("connect") }
            Button("Disconnect") { model.menu("disconnect") }
                .disabled(!state.value.canDisconnect)
            Divider()
            Menu("Saved Servers") {
                if state.value.servers.isEmpty {
                    Text("No saved servers")
                }
                ForEach(Array(state.value.servers.enumerated()), id: \.offset) { i, s in
                    Button((s.connected ? "✓ " : "") + s.label) {
                        model.menu("connect_server", ["index": i])
                    }
                }
            }
            Divider()
            Button("Identity…") { model.menu("identity") }
            Button("Networks…") { model.menu("networks") }
        }
        CommandMenu("Actions") {
            Button("Channel List") { model.menu("list") }
                .disabled(!state.value.canList)
            Button("Transfers") { model.menu("dcc") }
            Button("XDCC Browser") { model.menu("xdcc") }
            Divider()
            Menu("NickServ") {
                Button("Register Nick…") { model.menu("nickserv_register") }
                Button("Identify…") { model.menu("nickserv_identify") }
                Button("Enter Verification Code…") { model.menu("nickserv_verify") }
                Divider()
                Button("Account Info") { model.menu("nickserv_info") }
                Button("Log Out") { model.menu("nickserv_logout") }
                Button("Help") { model.menu("nickserv_help") }
            }
            .disabled(!state.value.canNickServ)
            Divider()
            Button("Command Palette…") { model.paletteOpen = true }.keyboardShortcut("k", modifiers: .command)
        }
        CommandGroup(replacing: .toolbar) {
            Menu("Theme") {
                ForEach([("system", "System"), ("dark", "Dark"), ("light", "Light"), ("darcula", "Darcula")], id: \.0) { id, label in
                    Button((state.value.themeMode == id ? "✓ " : "") + label) { model.setPref("themeMode", id) }
                }
            }
            Menu("GUI") {
                ForEach([("modern", "Modern"), ("classic", "Classic"), ("studio", "Studio")], id: \.0) { id, label in
                    Button((state.value.navStyle == id ? "✓ " : "") + label) { model.setPref("navStyle", id) }
                }
            }
        }
    }
}

/// The few snapshot fields the menu bar shows, republished only when one of
/// them changes.
@MainActor
final class MenuState: ObservableObject {
    struct Value: Equatable {
        struct Server: Equatable {
            var label: String
            var connected: Bool
        }
        var canDisconnect = false
        var canList = false
        /// The active server finished registering (NickServ answers only then).
        var canNickServ = false
        var servers: [Server] = []
        var themeMode = ""
        var navStyle = ""
    }

    @Published private(set) var value = Value()

    func update(from snap: Snapshot) {
        let active = AppModel.activeSession(in: snap)
        let next = Value(
            canDisconnect: active?.connected ?? false || active?.connecting ?? false,
            canList: active?.connected ?? false,
            canNickServ: active?.registered ?? false,
            servers: snap.servers.map { .init(label: $0.label ?? $0.name, connected: $0.connected ?? false) },
            themeMode: snap.prefs.themeMode,
            navStyle: snap.prefs.navStyle
        )
        if next != value { value = next }
    }
}
