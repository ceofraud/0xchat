import SwiftUI

/// The painted icons the nav shells use (ported from theme/glyphs.rs):
/// each is a few strokes, so there's no asset or font coverage to depend on.
enum Glyph {
    case identity, networks, transfers, xdcc, settings, menu, addServer, signal, listAdd, check, cross
}

struct GlyphView: View {
    var glyph: Glyph
    var color: Color
    var body: some View {
        Canvas { ctx, size in
            let rect = CGRect(origin: .zero, size: size)
            draw(glyph, in: &ctx, rect: rect, color: color)
        }
    }
}

/// The square a painted glyph lives in: centered, 44% of its cell.
private func glyphBox(_ r: CGRect) -> CGRect {
    CGRect(x: r.midX - r.width * 0.22, y: r.midY - r.height * 0.22, width: r.width * 0.44, height: r.height * 0.44)
}

private func line(_ ctx: inout GraphicsContext, _ a: CGPoint, _ b: CGPoint, _ color: Color, _ w: CGFloat) {
    var p = Path()
    p.move(to: a)
    p.addLine(to: b)
    ctx.stroke(p, with: .color(color), style: StrokeStyle(lineWidth: w, lineCap: .butt))
}

private func circle(_ ctx: inout GraphicsContext, _ c: CGPoint, _ r: CGFloat, _ color: Color) {
    ctx.fill(Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2)), with: .color(color))
}

private func circleStroke(_ ctx: inout GraphicsContext, _ c: CGPoint, _ r: CGFloat, _ color: Color, _ w: CGFloat) {
    ctx.stroke(Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2)),
               with: .color(color), lineWidth: w)
}

private func draw(_ glyph: Glyph, in ctx: inout GraphicsContext, rect: CGRect, color fg: Color) {
    switch glyph {
    case .addServer:
        let g = glyphBox(rect)
        let barH = g.height * 0.34
        let gap = g.height - barH * 2
        let ledR = barH * 0.14
        for i in 0..<2 {
            let bar = CGRect(x: g.minX, y: g.minY + CGFloat(i) * (barH + gap), width: g.width, height: barH)
            // stroked inside: inset by half the stroke
            let path = Path(roundedRect: bar.insetBy(dx: 0.7, dy: 0.7), cornerRadius: barH * 0.2)
            ctx.stroke(path, with: .color(fg), lineWidth: 1.4)
            circle(&ctx, CGPoint(x: bar.minX + bar.height * 0.5, y: bar.midY), ledR, fg)
        }
    case .menu:
        let g = glyphBox(rect)
        for t in [0.0, 0.5, 1.0] {
            let y = g.minY + g.height * t
            line(&ctx, CGPoint(x: g.minX, y: y), CGPoint(x: g.maxX, y: y), fg, 2)
        }
    case .transfers:
        let g = glyphBox(rect)
        let cx = g.midX
        let tipY = g.minY + g.height * 0.62
        line(&ctx, CGPoint(x: cx, y: g.minY), CGPoint(x: cx, y: tipY - 1), fg, 2)
        let head = g.width * 0.22
        var tri = Path()
        tri.move(to: CGPoint(x: cx - head, y: tipY - head))
        tri.addLine(to: CGPoint(x: cx + head, y: tipY - head))
        tri.addLine(to: CGPoint(x: cx, y: tipY + head * 0.6))
        tri.closeSubpath()
        ctx.fill(tri, with: .color(fg))
        let lip = g.maxY - g.height * 0.22
        line(&ctx, CGPoint(x: g.minX, y: lip), CGPoint(x: g.minX, y: g.maxY), fg, 2)
        line(&ctx, CGPoint(x: g.maxX, y: lip), CGPoint(x: g.maxX, y: g.maxY), fg, 2)
        line(&ctx, CGPoint(x: g.minX, y: g.maxY), CGPoint(x: g.maxX, y: g.maxY), fg, 2)
    case .xdcc:
        let g = glyphBox(rect)
        for (t, w) in [(0.0, 1.0), (0.3, 1.0), (0.6, 0.45)] {
            let y = g.minY + g.height * t
            line(&ctx, CGPoint(x: g.minX, y: y), CGPoint(x: g.minX + g.width * w, y: y), fg, 1.6)
        }
        let r = g.width * 0.26
        let c = CGPoint(x: g.maxX - r * 0.8, y: g.maxY - r * 0.8)
        circleStroke(&ctx, c, r, fg, 1.6)
        let d = r * 0.70710678
        line(&ctx, CGPoint(x: c.x + d, y: c.y + d), CGPoint(x: c.x + d + r * 0.7, y: c.y + d + r * 0.7), fg, 1.6)
    case .identity:
        let g = glyphBox(rect)
        let headR = g.width * 0.24
        let headC = CGPoint(x: g.midX, y: g.minY + headR)
        circle(&ctx, headC, headR, fg)
        let topY = headC.y + headR * 1.35
        let halfW = g.width * 0.32
        var p = Path()
        p.move(to: CGPoint(x: g.midX - halfW, y: g.maxY))
        p.addLine(to: CGPoint(x: g.midX + halfW, y: g.maxY))
        p.addLine(to: CGPoint(x: g.midX + halfW * 0.55, y: topY))
        p.addLine(to: CGPoint(x: g.midX - halfW * 0.55, y: topY))
        p.closeSubpath()
        ctx.fill(p, with: .color(fg))
    case .networks:
        let g = glyphBox(rect)
        let r = g.width * 0.14
        let top = CGPoint(x: g.midX, y: g.minY + r)
        let bl = CGPoint(x: g.minX + r, y: g.maxY - r)
        let br = CGPoint(x: g.maxX - r, y: g.maxY - r)
        line(&ctx, top, bl, fg, 1.4)
        line(&ctx, top, br, fg, 1.4)
        line(&ctx, bl, br, fg, 1.4)
        for p in [top, bl, br] { circle(&ctx, p, r, fg) }
    case .settings:
        let g = glyphBox(rect)
        let c = CGPoint(x: g.midX, y: g.midY)
        let rOuter = g.width * 0.5
        let rInner = rOuter * 0.6
        circleStroke(&ctx, c, rInner, fg, 1.4)
        for i in 0..<8 {
            let a = Double(i) / 8 * 2 * Double.pi
            line(&ctx, CGPoint(x: c.x + cos(a) * rInner, y: c.y + sin(a) * rInner),
                 CGPoint(x: c.x + cos(a) * rOuter, y: c.y + sin(a) * rOuter), fg, 1.4)
        }
    case .signal:
        let pad = rect.width * 0.16
        let origin = CGPoint(x: rect.midX, y: rect.maxY - pad)
        let maxR = rect.height * 0.5 - pad * 0.3
        circle(&ctx, origin, rect.width * 0.07, fg)
        let span = Double.pi / 4
        for frac in [0.42, 0.7, 1.0] {
            let r = maxR * frac
            var p = Path()
            for s in 0...10 {
                let t = -Double.pi / 2 - span + (2 * span) * Double(s) / 10
                let pt = CGPoint(x: origin.x + r * cos(t), y: origin.y + r * sin(t))
                if s == 0 { p.move(to: pt) } else { p.addLine(to: pt) }
            }
            ctx.stroke(p, with: .color(fg), lineWidth: 1.6)
        }
    case .listAdd:
        let g = glyphBox(rect)
        for (t, w) in [(0.0, 1.0), (0.35, 1.0), (0.7, 0.4)] {
            let y = g.minY + g.height * t
            line(&ctx, CGPoint(x: g.minX, y: y), CGPoint(x: g.minX + g.width * w, y: y), fg, 1.5)
        }
        let arm = g.width * 0.22
        let c = CGPoint(x: g.maxX - arm, y: g.maxY - arm)
        line(&ctx, CGPoint(x: c.x - arm, y: c.y), CGPoint(x: c.x + arm, y: c.y), fg, 1.5)
        line(&ctx, CGPoint(x: c.x, y: c.y - arm), CGPoint(x: c.x, y: c.y + arm), fg, 1.5)
    case .check:
        let w = max(rect.width * 0.15, 1.2)
        let r = rect.insetBy(dx: rect.width * 0.2, dy: rect.height * 0.2)
        var p = Path()
        p.move(to: CGPoint(x: r.minX, y: r.midY))
        p.addLine(to: CGPoint(x: r.minX + r.width * 0.36, y: r.maxY))
        p.addLine(to: CGPoint(x: r.maxX, y: r.minY))
        ctx.stroke(p, with: .color(fg), style: StrokeStyle(lineWidth: w, lineCap: .round, lineJoin: .round))
    case .cross:
        let w = max(rect.width * 0.115, 1.2)
        let r = rect.insetBy(dx: rect.width * 0.2, dy: rect.height * 0.2)
        line(&ctx, CGPoint(x: r.minX, y: r.minY), CGPoint(x: r.maxX, y: r.maxY), fg, w)
        line(&ctx, CGPoint(x: r.maxX, y: r.minY), CGPoint(x: r.minX, y: r.maxY), fg, w)
    }
}
