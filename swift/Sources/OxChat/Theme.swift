import AppKit
import SwiftUI

extension Color {
    init(hex: String) {
        self.init(nsColor: NSColor(hex: hex))
    }
}

extension NSColor {
    convenience init(hex: String) {
        var h = hex
        if h.hasPrefix("#") { h.removeFirst() }
        let v = UInt32(h, radix: 16) ?? 0
        self.init(
            srgbRed: CGFloat((v >> 16) & 0xff) / 255,
            green: CGFloat((v >> 8) & 0xff) / 255,
            blue: CGFloat(v & 0xff) / 255,
            alpha: 1
        )
    }

    /// Blend toward `other` by `t`, per channel in sRGB.
    func mixed(_ other: NSColor, _ t: CGFloat) -> NSColor {
        let a = usingColorSpace(.sRGB) ?? self, b = other.usingColorSpace(.sRGB) ?? other
        return NSColor(srgbRed: a.redComponent + (b.redComponent - a.redComponent) * t,
                       green: a.greenComponent + (b.greenComponent - a.greenComponent) * t,
                       blue: a.blueComponent + (b.blueComponent - a.blueComponent) * t, alpha: 1)
    }

    /// Near-black or near-white, whichever reads on this color.
    var readable: NSColor {
        let c = usingColorSpace(.sRGB) ?? self
        func chan(_ v: CGFloat) -> CGFloat { v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4) }
        let l = 0.2126 * chan(c.redComponent) + 0.7152 * chan(c.greenComponent) + 0.0722 * chan(c.blueComponent)
        return l > 0.4 ? NSColor(srgbRed: 0.08, green: 0.09, blue: 0.1, alpha: 1) : NSColor(srgbRed: 0.97, green: 0.97, blue: 0.98, alpha: 1)
    }
}

/// The resolved colors of the active theme, as SwiftUI colors.
struct Pal: Equatable {
    let raw: PaletteColors
    let accent: Color
    let onAccent: Color
    let nsAccent: NSColor

    init(_ p: PaletteColors) {
        raw = p
        if p.systemAccent {
            nsAccent = NSColor.controlAccentColor
            accent = Color(nsColor: nsAccent)
            onAccent = .white
        } else {
            nsAccent = NSColor(hex: p.accent)
            accent = Color(hex: p.accent)
            onAccent = Color(hex: p.onAccent)
        }
    }

    var dark: Bool { raw.dark }
    var bg: Color { Color(hex: raw.bg) }
    var surface: Color { Color(hex: raw.surface) }
    var raised: Color { Color(hex: raw.raised) }
    var sel: Color { Color(hex: raw.sel) }
    var well: Color { Color(hex: raw.well) }
    var border: Color { Color(hex: raw.border) }
    var borderStrong: Color { Color(hex: raw.borderStrong) }
    var text: Color { Color(hex: raw.text) }
    var muted: Color { Color(hex: raw.textMuted) }
    var faint: Color { Color(hex: raw.textFaint) }
    var success: Color { Color(hex: raw.success) }
    var warning: Color { Color(hex: raw.warning) }
    var danger: Color { Color(hex: raw.danger) }

    var nsBg: NSColor { NSColor(hex: raw.bg) }
    var nsText: NSColor { NSColor(hex: raw.text) }
    var nsMuted: NSColor { NSColor(hex: raw.textMuted) }
    var nsBorder: NSColor { NSColor(hex: raw.border) }
    var nsSurface: NSColor { NSColor(hex: raw.surface) }

    /// The connection-state dot: success when connected, faint otherwise.
    func connectionDot(_ connected: Bool) -> Color { connected ? success : faint }
}

/// App-wide typography: the UI font at the user's size, and the chat font.
struct Typo: Equatable {
    var size: CGFloat
    var family: String?
    var chatSize: CGFloat
    var chatFamily: String?

    init(_ p: Prefs) {
        size = CGFloat(p.uiFontSize)
        family = p.uiFont?.family
        chatSize = CGFloat(p.chatFontSize)
        chatFamily = p.chatFont?.family
    }

    private func make(_ s: CGFloat, weight: Font.Weight = .regular) -> Font {
        if let family { return .custom(family, size: s).weight(weight) }
        return .system(size: s, weight: weight)
    }

    var body: Font { make(size) }
    var strong: Font { make(size, weight: .semibold) }
    var small: Font { make(max(size - 2, 1)) }
    var heading: Font { make(size + 2, weight: .semibold) }
    var mono: Font { .custom("Hack", size: 12) }

    var chatNS: NSFont { Fonts.chat(family: chatFamily, size: chatSize, bold: false) }
    var chatBoldNS: NSFont { Fonts.chat(family: chatFamily, size: chatSize, bold: true) }
}

enum Fonts {
    static func registerBundled() {
        for name in ["Hack-Regular", "Hack-Bold"] {
            if let url = resourceURL(name, "ttf") {
                CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
            }
        }
    }

    static func chat(family: String?, size: CGFloat, bold: Bool) -> NSFont {
        if let family, let f = NSFont(name: family, size: size) {
            if bold, let b = NSFontManager.shared.convert(f, toHaveTrait: .boldFontMask) as NSFont? { return b }
            return f
        }
        return NSFont(name: bold ? "Hack-Bold" : "Hack-Regular", size: size)
            ?? NSFont.monospacedSystemFont(ofSize: size, weight: bold ? .bold : .regular)
    }
}

private struct PalKey: EnvironmentKey { static let defaultValue = Pal(PaletteColors(
    variant: "dark", dark: true, systemAccent: false, bg: "#0e0f11", surface: "#141518", raised: "#1e2024",
    sel: "#24272c", well: "#08090a", border: "#26282d", borderStrong: "#383b42", text: "#e6e7e9",
    textMuted: "#a0a3a9", textFaint: "#797d85", accent: "#e2703a", onAccent: "#0b0c0e",
    success: "#50c878", warning: "#f0be50", danger: "#dc5a5a")) }
private struct TypoKey: EnvironmentKey { static let defaultValue = Typo(Prefs.placeholder) }

extension EnvironmentValues {
    var pal: Pal {
        get { self[PalKey.self] }
        set { self[PalKey.self] = newValue }
    }
    var typo: Typo {
        get { self[TypoKey.self] }
        set { self[TypoKey.self] = newValue }
    }
}

extension Prefs {
    static let placeholder = Prefs(
        navStyle: "modern", themeMode: "system", darkTheme: "darcula", accentMode: "brand", density: "classic",
        timeDisplay: "seconds", motdDisplay: "inline", showPings: false, sidebarOpen: true, showUsers: true,
        saveChannelHistory: true, channelHistoryLines: 1000, autoRejoin: true, uiFont: nil, uiFontSize: 13,
        chatFont: nil, chatFontSize: 12, downloadDir: "", dccAutoAccept: false, trackDownloads: false,
        saveXdccPacks: true, xdccCleanup: true, xdccCleanupAfter: 7, xdccCleanupUnit: "days",
        dccAddress: "", dccPorts: "", autoReconnect: false)
}

/// The app's single corner radius (macOS).
let radius: CGFloat = 9

// MARK: - components

/// A hairline-outlined, unfilled section container (the egui `card`).
struct Card<Content: View>: View {
    @Environment(\.pal) var pal
    var padding: CGFloat = 12
    var fill: Color? = nil
    @ViewBuilder var content: Content
    var body: some View {
        content
            .padding(padding)
            .background(RoundedRectangle(cornerRadius: radius).fill(fill ?? .clear))
            .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
    }
}

/// The rounded, filled strip above a transcript or nick list (egui `header_box`).
struct HeaderBox<Content: View>: View {
    @Environment(\.pal) var pal
    @ViewBuilder var content: Content
    var body: some View {
        content
            .padding(.horizontal, 10).padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: radius).fill(pal.raised))
            .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(pal.border, lineWidth: 1))
    }
}

struct Hairline: View {
    @Environment(\.pal) var pal
    var body: some View { Rectangle().fill(pal.border).frame(height: 1) }
}

struct VHairline: View {
    @Environment(\.pal) var pal
    var body: some View { Rectangle().fill(pal.border).frame(width: 1) }
}

struct Caption: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var text: String
    init(_ t: String) { text = t }
    var body: some View { Text(text).font(typo.small).foregroundColor(pal.muted) }
}

struct Dot: View {
    var color: Color
    var size: CGFloat = 6
    var body: some View { Circle().fill(color).frame(width: size, height: size) }
}

/// Ghost button: hairline outline, no fill until hovered.
struct GhostButtonStyle: ButtonStyle {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @Environment(\.isEnabled) var enabled
    func makeBody(configuration: Configuration) -> some View {
        Hover { hovered in
            configuration.label
                .font(typo.body)
                .foregroundColor(enabled ? pal.text : pal.faint)
                .padding(.horizontal, 10).padding(.vertical, 3)
                .frame(minHeight: 24)
                .background(RoundedRectangle(cornerRadius: radius)
                    .fill(configuration.isPressed ? pal.sel : (hovered && enabled ? pal.raised : .clear)))
                .overlay(RoundedRectangle(cornerRadius: radius)
                    .strokeBorder(configuration.isPressed ? pal.accent : (hovered && enabled ? pal.borderStrong : pal.border), lineWidth: 1))
        }
    }
}

/// The one accent-filled button.
struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @Environment(\.isEnabled) var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(typo.body)
            .foregroundColor(pal.onAccent)
            .padding(.horizontal, 10).padding(.vertical, 3)
            .frame(minHeight: 24)
            .background(RoundedRectangle(cornerRadius: radius).fill(pal.accent.opacity(configuration.isPressed ? 0.8 : 1)))
            .opacity(enabled ? 1 : 0.45)
    }
}

struct QuietDangerButtonStyle: ButtonStyle {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    @Environment(\.isEnabled) var enabled
    func makeBody(configuration: Configuration) -> some View {
        Hover { hovered in
            configuration.label
                .font(typo.body)
                .foregroundColor(enabled ? pal.danger : pal.faint)
                .padding(.horizontal, 10).padding(.vertical, 3)
                .frame(minHeight: 24)
                .background(RoundedRectangle(cornerRadius: radius).fill(hovered && enabled ? pal.raised : .clear))
                .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(enabled ? pal.danger.opacity(0.5) : pal.border, lineWidth: 1))
        }
    }
}

/// Tracks hover for a view that needs to restyle itself.
struct Hover<Content: View>: View {
    @State private var hovered = false
    @ViewBuilder var content: (Bool) -> Content
    var body: some View {
        content(hovered).onHover { hovered = $0 }
    }
}

/// A selectable "pill" used by the Settings pickers and tab strips.
struct SelectableLabel: View {
    @Environment(\.pal) var pal
    @Environment(\.typo) var typo
    var title: String
    var selected: Bool
    var action: () -> Void
    var body: some View {
        Hover { hovered in
            Button(action: action) {
                Text(title).font(typo.body)
                    .foregroundColor(selected ? pal.text : pal.muted)
                    .padding(.horizontal, 8).padding(.vertical, 2)
                    .background(RoundedRectangle(cornerRadius: radius - 2)
                        .fill(selected ? pal.sel : (hovered ? pal.raised : .clear)))
            }
            .buttonStyle(.plain)
        }
    }
}

extension View {
    func pointer() -> some View {
        onHover { inside in
            if inside { NSCursor.pointingHand.push() } else { NSCursor.pop() }
        }
    }
}

/// A bundled resource. The .app carries them in Contents/Resources; a
/// bare `swift build` binary finds SwiftPM's bundle beside itself. Not
/// `Bundle.module`, whose accessor calls `fatalError` when the bundle isn't
/// at the build-time path — i.e. on any machine but the one that built it.
func resourceURL(_ name: String, _ ext: String) -> URL? {
    let file = "\(name).\(ext)"
    var dirs: [URL] = []
    if let r = Bundle.main.resourceURL { dirs.append(r) }
    if let exe = Bundle.main.executableURL?.deletingLastPathComponent() {
        dirs.append(exe.appendingPathComponent("OxChat_OxChat.bundle/Contents/Resources/Resources"))
        dirs.append(exe.appendingPathComponent("OxChat_OxChat.bundle/Resources"))
    }
    return dirs.map { $0.appendingPathComponent(file) }
        .first { FileManager.default.fileExists(atPath: $0.path) }
}
