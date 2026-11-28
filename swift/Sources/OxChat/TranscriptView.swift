import AppKit
import SwiftUI

extension NSAttributedString.Key {
    static let oxNick = NSAttributedString.Key("oxchat.nick")
    static let oxChannel = NSAttributedString.Key("oxchat.channel")
    static let oxRun = NSAttributedString.Key("oxchat.run")
    static let oxMention = NSAttributedString.Key("oxchat.mention")
    static let oxDivider = NSAttributedString.Key("oxchat.divider")
}

struct TranscriptActions {
    var nickClick: (String) -> Void = { _ in }
    var nickMenu: (String) -> NSMenu? = { _ in nil }
    var channelJoin: (String) -> Void = { _ in }
    var channelMenu: (String) -> NSMenu? = { _ in nil }
    var toggleRun: (UInt64) -> Void = { _ in }
    var loadEarlier: () -> Void = {}
}

/// The message log: an `NSTextView`, so text selects and copies across
/// lines the way a terminal-style transcript should, with clickable nicks
/// and `#channel` mentions layered on as attributes.
struct TranscriptView: NSViewRepresentable {
    var rows: [TranscriptRow]
    var more: Bool
    var pal: Pal
    var typo: Typo
    var grouped: Bool
    /// Identity of what's shown; a change resets the scroll to the bottom.
    var identity: String
    var actions: TranscriptActions

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay
        scroll.borderType = .noBorder

        let tv = TranscriptTextView(frame: .zero)
        tv.isEditable = false
        tv.isSelectable = true
        tv.drawsBackground = false
        tv.isRichText = true
        tv.usesFindBar = true
        tv.isIncrementalSearchingEnabled = true
        tv.textContainerInset = NSSize(width: 4, height: 4)
        tv.isVerticallyResizable = true
        tv.isHorizontallyResizable = false
        tv.autoresizingMask = [.width]
        tv.textContainer?.widthTracksTextView = true
        tv.textContainer?.lineFragmentPadding = 0
        tv.linkTextAttributes = [:]
        tv.allowsUndo = false
        scroll.documentView = tv
        context.coordinator.tv = tv
        context.coordinator.scroll = scroll
        scroll.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(
            context.coordinator, selector: #selector(Coordinator.boundsChanged(_:)),
            name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        let c = context.coordinator
        guard let tv = c.tv else { return }
        tv.actions = actions
        tv.pal = pal
        tv.insertionPointColor = pal.nsText
        tv.selectedTextAttributes = [.backgroundColor: pal.nsAccent.withAlphaComponent(0.25)]
        c.loadEarlier = actions.loadEarlier
        c.more = more

        let style = Style(pal: pal, typo: typo, grouped: grouped)
        let identityChanged = c.identity != identity
        let styleChanged = c.style != style
        if identityChanged || styleChanged {
            c.identity = identity
            c.style = style
            c.reset()
        }
        c.apply(rows: rows, style: style, forceBottom: identityChanged)
    }

    struct Style: Equatable {
        var pal: Pal
        var typo: Typo
        var grouped: Bool
    }

    @MainActor
    final class Coordinator: NSObject {
        weak var tv: TranscriptTextView?
        weak var scroll: NSScrollView?
        var identity = ""
        var style: Style?
        var loadEarlier: () -> Void = {}
        /// Older rows exist beyond the window shown.
        var more = false
        private var shown: [TranscriptRow] = []
        private var offsets: [Int] = []
        private var stick = true
        private var applying = false
        private var requestedEarlier = false

        func reset() {
            shown = []
            offsets = []
            tv?.textStorage?.setAttributedString(NSAttributedString())
            stick = true
            requestedEarlier = false
        }

        @objc func boundsChanged(_ n: Notification) {
            guard !applying, let scroll, let doc = scroll.documentView else { return }
            let visible = scroll.contentView.bounds
            stick = visible.maxY >= doc.frame.height - 24
            if visible.minY <= 2, more, !requestedEarlier, !shown.isEmpty {
                requestedEarlier = true
                loadEarlier()
            }
        }

        func apply(rows: [TranscriptRow], style: Style, forceBottom: Bool) {
            guard let tv, let storage = tv.textStorage, let scroll else { return }
            applying = true
            defer {
                applying = false
                requestedEarlier = false
            }
            let wasStuck = stick || forceBottom

            // The rows are a sliding window of the newest N, so in a busy
            // channel every new message also drops one off the front. Trim
            // those in place rather than rebuilding everything, holding the
            // view where it was if the user has scrolled up.
            if let first = rows.first, let k = shown.firstIndex(of: first), k > 0, k < offsets.count,
               let lm = tv.layoutManager {
                let cut = offsets[k] + 1 // row k's text starts with the separating newline
                let glyph = lm.glyphIndexForCharacter(at: offsets[k])
                let lift = lm.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil).minY
                let origin = scroll.contentView.bounds.origin
                storage.deleteCharacters(in: NSRange(location: 0, length: min(cut, storage.length)))
                offsets = offsets[k...].map { max($0 - cut, 0) }
                shown = Array(shown[k...])
                if !wasStuck {
                    tv.layoutManager?.ensureLayout(for: tv.textContainer!)
                    scroll.contentView.scroll(to: NSPoint(x: origin.x, y: max(0, origin.y - lift)))
                    scroll.reflectScrolledClipView(scroll.contentView)
                }
            }

            // Reuse the common prefix: appending to a transcript replaces
            // only its tail, which keeps selection and scroll position.
            var common = 0
            while common < min(rows.count, shown.count), rows[common] == shown[common] { common += 1 }
            // the front moved (earlier rows loaded, or scrollback dropped)
            if common == 0 || rows.first?.abs != shown.first?.abs { common = 0 }

            // anchor: first visible row, to hold position across a front change
            let anchorY = scroll.contentView.bounds.minY
            var anchorRowAbs: UInt64?
            var anchorDelta: CGFloat = 0
            if !wasStuck, common == 0, !shown.isEmpty, let lm = tv.layoutManager, let tc = tv.textContainer {
                let pt = NSPoint(x: 0, y: anchorY + tv.textContainerInset.height)
                let idx = lm.characterIndex(for: pt, in: tc, fractionOfDistanceBetweenInsertionPoints: nil)
                if let r = offsets.lastIndex(where: { $0 <= idx }), r < shown.count {
                    anchorRowAbs = shown[r].key
                    let glyph = lm.glyphIndexForCharacter(at: offsets[r])
                    anchorDelta = anchorY - lm.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil).minY
                }
            }

            let builder = Builder(style: style)
            if common == 0 {
                let (text, offs) = builder.build(rows: rows, from: 0)
                storage.setAttributedString(text)
                offsets = offs
            } else if common < rows.count || common < shown.count {
                let startOffset = common < offsets.count ? offsets[common] : storage.length
                let (text, offs) = builder.build(rows: rows, from: common, base: startOffset)
                storage.replaceCharacters(in: NSRange(location: startOffset, length: storage.length - startOffset),
                                          with: text)
                offsets = Array(offsets[0..<common]) + offs
            }
            shown = rows

            tv.layoutManager?.ensureLayout(for: tv.textContainer!)
            if wasStuck {
                tv.scrollToEndOfDocument(nil)
            } else if let anchorRowAbs, let r = rows.firstIndex(where: { $0.key == anchorRowAbs }),
                      let lm = tv.layoutManager {
                let glyph = lm.glyphIndexForCharacter(at: offsets[r])
                let y = lm.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil).minY + anchorDelta
                scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
                scroll.reflectScrolledClipView(scroll.contentView)
            }
            tv.window?.invalidateCursorRects(for: tv)
        }
    }

    /// Turns rows into attributed text.
    struct Builder {
        var style: Style

        func font(bold: Bool) -> NSFont { bold ? style.typo.chatBoldNS : style.typo.chatNS }

        func attributed(_ runs: [Run], row: TranscriptRow, base: [NSAttributedString.Key: Any]) -> NSMutableAttributedString {
            let out = NSMutableAttributedString()
            for r in runs {
                var a = base
                a[.foregroundColor] = NSColor(hex: r.c)
                if let bg = r.bg { a[.backgroundColor] = NSColor(hex: bg) }
                if r.b == true { a[.font] = font(bold: true) }
                if r.i == true { a[.obliqueness] = 0.2 }
                if r.u == true { a[.underlineStyle] = NSUnderlineStyle.single.rawValue }
                out.append(NSAttributedString(string: r.t, attributes: a))
            }
            return out
        }

        func paragraph(before: CGFloat = 0, after: CGFloat = 4, clip: Bool = false) -> NSParagraphStyle {
            let p = NSMutableParagraphStyle()
            p.paragraphSpacingBefore = before
            p.paragraphSpacing = after
            p.lineBreakMode = clip ? .byClipping : .byWordWrapping
            return p
        }

        func line(_ text: String, color: NSColor, font: NSFont, para: NSParagraphStyle,
                  extra: [NSAttributedString.Key: Any] = [:]) -> NSAttributedString {
            var a: [NSAttributedString.Key: Any] = [.foregroundColor: color, .font: font, .paragraphStyle: para]
            a.merge(extra) { $1 }
            return NSAttributedString(string: text, attributes: a)
        }

        func build(rows: [TranscriptRow], from start: Int, base: Int = 0) -> (NSAttributedString, [Int]) {
            let out = NSMutableAttributedString()
            var offsets: [Int] = []
            let chat = style.typo.chatNS
            let uiSmall = NSFont.systemFont(ofSize: max(style.typo.size - 2, 9))
            let tight = paragraph(after: 4)
            for i in start..<rows.count {
                let row = rows[i]
                offsets.append(base + out.length)
                let term = ""
                if i > 0 { out.append(NSAttributedString(string: "\n", attributes: [.font: chat])) }
                var baseAttrs: [NSAttributedString.Key: Any] = [.font: chat]
                switch row.k {
                case "day":
                    let rule = String(repeating: "─", count: 400)
                    let p = paragraph(before: 8, after: 6, clip: true)
                    out.append(line((row.label ?? "") + "  ", color: style.pal.nsMuted, font: uiSmall, para: p,
                                    extra: [.oxDivider: true]))
                    out.append(line(rule + term, color: style.pal.nsBorder, font: uiSmall, para: p))
                case "unread":
                    let p = paragraph(before: 6, after: 6, clip: true)
                    out.append(line("New messages  ", color: style.pal.nsAccent, font: uiSmall, para: p))
                    out.append(line(String(repeating: "─", count: 400) + term, color: style.pal.nsAccent.withAlphaComponent(0.5),
                                    font: uiSmall, para: p))
                case "run":
                    baseAttrs[.paragraphStyle] = tight
                    baseAttrs[.oxRun] = row.abs
                    let s = NSMutableAttributedString(string: (row.label ?? "") + term, attributes: baseAttrs)
                    s.addAttribute(.foregroundColor, value: style.pal.nsMuted, range: NSRange(location: 0, length: s.length))
                    out.append(s)
                case "head":
                    let before: CGFloat = i == 0 ? 0 : 8
                    baseAttrs[.paragraphStyle] = paragraph(before: before, after: 0)
                    let head = attributed(row.head ?? [], row: row, base: baseAttrs)
                    markNick(head, row.nick)
                    var body = baseAttrs
                    body[.paragraphStyle] = paragraph(after: 1)
                    let b = attributed(row.runs ?? [], row: row, base: body)
                    markChannels(b, row.channels, offset: 0)
                    out.append(head)
                    out.append(NSAttributedString(string: "\n", attributes: baseAttrs))
                    out.append(b)
                    out.append(NSAttributedString(string: term, attributes: body))
                    if row.mention == true { out.addAttribute(.oxMention, value: true, range: NSRange(location: out.length - (head.length + b.length + 1 + term.count), length: head.length + b.length + 1 + term.count)) }
                case "cont":
                    baseAttrs[.paragraphStyle] = paragraph(after: 1)
                    let b = attributed(row.runs ?? [], row: row, base: baseAttrs)
                    markChannels(b, row.channels, offset: 0)
                    let start = out.length
                    out.append(b)
                    out.append(NSAttributedString(string: term, attributes: baseAttrs))
                    if row.mention == true { out.addAttribute(.oxMention, value: true, range: NSRange(location: start, length: out.length - start)) }
                default:
                    baseAttrs[.paragraphStyle] = tight
                    let s = attributed(row.runs ?? [], row: row, base: baseAttrs)
                    markNick(s, row.nick)
                    markChannels(s, row.channels, offset: 0)
                    let start = out.length
                    out.append(s)
                    out.append(NSAttributedString(string: term, attributes: baseAttrs))
                    if row.mention == true { out.addAttribute(.oxMention, value: true, range: NSRange(location: start, length: out.length - start)) }
                }
            }
            return (out, offsets)
        }

        func markNick(_ s: NSMutableAttributedString, _ spans: [Span]?) {
            for sp in spans ?? [] where sp.start + sp.len <= s.length {
                s.addAttribute(.oxNick, value: sp.name, range: NSRange(location: sp.start, length: sp.len))
            }
        }

        func markChannels(_ s: NSMutableAttributedString, _ spans: [Span]?, offset: Int) {
            for sp in spans ?? [] where offset + sp.start + sp.len <= s.length {
                s.addAttribute(.oxChannel, value: sp.name, range: NSRange(location: offset + sp.start, length: sp.len))
            }
        }
    }
}

final class TranscriptTextView: NSTextView {
    var actions = TranscriptActions()
    var pal: Pal?

    private func attribute(at event: NSEvent) -> (NSAttributedString.Key, Any, NSRange)? {
        let p = convert(event.locationInWindow, from: nil)
        guard let lm = layoutManager, let tc = textContainer, let storage = textStorage, storage.length > 0 else { return nil }
        let pt = NSPoint(x: p.x - textContainerInset.width, y: p.y - textContainerInset.height)
        var fraction: CGFloat = 0
        let glyph = lm.glyphIndex(for: pt, in: tc, fractionOfDistanceThroughGlyph: &fraction)
        let rect = lm.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: tc)
        guard rect.insetBy(dx: -1, dy: -1).contains(pt) else { return nil }
        let idx = lm.characterIndexForGlyph(at: glyph)
        guard idx < storage.length else { return nil }
        for key in [NSAttributedString.Key.oxNick, .oxChannel, .oxRun] {
            var range = NSRange()
            if let v = storage.attribute(key, at: idx, longestEffectiveRange: &range, in: NSRange(location: 0, length: storage.length)) {
                return (key, v, range)
            }
        }
        return nil
    }

    override func mouseDown(with event: NSEvent) {
        if let (key, value, _) = attribute(at: event) {
            switch key {
            case .oxNick where event.clickCount == 1:
                if let nick = value as? String { actions.nickClick(nick) }
                return
            case .oxChannel where event.clickCount == 2:
                if let chan = value as? String { actions.channelJoin(chan) }
                return
            case .oxRun:
                if let abs = value as? UInt64 { actions.toggleRun(abs) }
                return
            default: break
            }
        }
        super.mouseDown(with: event)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        if let (key, value, _) = attribute(at: event), let name = value as? String {
            if key == .oxNick, let m = actions.nickMenu(name) { return m }
            if key == .oxChannel, let m = actions.channelMenu(name) { return m }
        }
        // a read-only log: copy and select-all, not the editing menu
        let m = NSMenu()
        m.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "")
        return m
    }

    override func resetCursorRects() {
        super.resetCursorRects()
        guard let lm = layoutManager, let tc = textContainer, let storage = textStorage, storage.length > 0 else { return }
        let visibleGlyphs = lm.glyphRange(forBoundingRect: visibleRect, in: tc)
        let visibleChars = lm.characterRange(forGlyphRange: visibleGlyphs, actualGlyphRange: nil)
        for key in [NSAttributedString.Key.oxNick, .oxChannel, .oxRun] {
            storage.enumerateAttribute(key, in: visibleChars) { value, range, _ in
                guard value != nil else { return }
                let g = lm.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
                lm.enumerateEnclosingRects(forGlyphRange: g, withinSelectedGlyphRange: NSRange(location: NSNotFound, length: 0),
                                           in: tc) { rect, _ in
                    self.addCursorRect(rect.offsetBy(dx: self.textContainerInset.width, dy: self.textContainerInset.height),
                                       cursor: .pointingHand)
                }
            }
        }
    }

    override func drawBackground(in rect: NSRect) {
        super.drawBackground(in: rect)
        guard let lm = layoutManager, let tc = textContainer, let storage = textStorage, let pal else { return }
        storage.enumerateAttribute(.oxMention, in: NSRange(location: 0, length: storage.length)) { v, range, _ in
            guard v != nil else { return }
            let g = lm.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
            let r = lm.boundingRect(forGlyphRange: g, in: tc).offsetBy(dx: textContainerInset.width, dy: textContainerInset.height)
            guard r.intersects(rect) else { return }
            pal.nsAccent.setFill()
            NSRect(x: 0, y: r.minY, width: 2, height: r.height).fill()
        }
    }
}
