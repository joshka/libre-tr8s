// Draws the app's icon: four faders over four step pads, in the panel's colours.
// swift icon.swift OUT.iconset
import AppKit

let out = CommandLine.arguments[1]
try! FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)

func rgb(_ hex: Int, _ alpha: CGFloat = 1) -> CGColor {
    let part = { (shift: Int) in CGFloat((hex >> shift) & 0xff) / 255 }
    return CGColor(srgbRed: part(16), green: part(8), blue: part(0), alpha: alpha)
}

func round(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: CGFloat) -> CGPath {
    CGPath(roundedRect: CGRect(x: x, y: y, width: w, height: h), cornerWidth: r, cornerHeight: r, transform: nil)
}

func shade(_ c: CGContext, _ path: CGPath, _ top: CGColor, _ bottom: CGColor) {
    let box = path.boundingBox
    c.saveGState()
    c.addPath(path)
    c.clip()
    let colours = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: [top, bottom] as CFArray, locations: [0, 1])!
    c.drawLinearGradient(colours, start: CGPoint(x: 0, y: box.maxY), end: CGPoint(x: 0, y: box.minY), options: [])
    c.restoreGState()
}

func fill(_ c: CGContext, _ path: CGPath, _ colour: CGColor, glow: CGFloat = 0) {
    c.saveGState()
    if glow > 0 { c.setShadow(offset: .zero, blur: glow * c.ctm.a, color: colour) }
    c.addPath(path)
    c.setFillColor(colour)
    c.fillPath()
    c.restoreGState()
}

// On a 1024 grid, with Apple's margin of 100 around the shape.
func draw(_ c: CGContext, small: Bool) {
    let body = round(100, 100, 824, 824, 186)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -10 * c.ctm.a), blur: 22 * c.ctm.a, color: rgb(0x000000, 0.35))
    c.addPath(body)
    c.setFillColor(rgb(0x1a1b1f))
    c.fillPath()
    c.restoreGState()
    shade(c, body, rgb(0x3a3c43), rgb(0x141518))

    let pads: [(Int, Int)] = [(0xff5a4a, 0xf0200f), (0xff9a5c, 0xf56a1e), (0xffe489, 0xf8c93c), (0xffffff, 0xdcdfe6)]
    let faders = [(0x8a6cff, 0.62), (0xe452c8, 0.28), (0xf070e8, 0.80), (0x8a6cff, 0.45)]
    let width: CGFloat = small ? 158 : 146
    let step: CGFloat = small ? 170 : 172
    let left = 512 - (step * 3 + width) / 2
    for n in 0..<4 {
        let x = left + CGFloat(n) * step
        // Pad.
        let pad = round(x, 176, width, small ? 250 : 216, 30)
        fill(c, pad, rgb(pads[n].1), glow: small ? 0 : 34)
        shade(c, pad, rgb(pads[n].0), rgb(pads[n].1))
        // Fader: a lit slot and its cap.
        let middle = x + width / 2
        let slot: CGFloat = small ? 64 : 44
        let (low, high): (CGFloat, CGFloat) = (small ? 490 : 462, 852)
        fill(c, round(middle - slot / 2, low, slot, high - low, slot / 2), rgb(faders[n].0), glow: small ? 0 : 26)
        if !small { fill(c, round(middle - 10, low + 12, 20, high - low - 24, 10), rgb(0x0b0b0d)) }
        let cap: CGFloat = small ? 96 : 76
        let y = low + 8 + (high - low - cap - 16) * CGFloat(faders[n].1)
        let knob = round(middle - width * 0.43, y, width * 0.86, cap, 16)
        c.saveGState()
        c.setShadow(offset: CGSize(width: 0, height: -8 * c.ctm.a), blur: 14 * c.ctm.a, color: rgb(0x000000, 0.6))
        c.addPath(knob)
        c.setFillColor(rgb(0x2c2e33))
        c.fillPath()
        c.restoreGState()
        shade(c, knob, rgb(0x6b6e77), rgb(0x2c2e33))
        let line: CGFloat = small ? 28 : 12
        fill(c, round(middle - width * 0.43, y + (cap - line) / 2, width * 0.86, line, 2), rgb(0xffffff))
    }
    // A thin light along the edge.
    c.saveGState()
    c.addPath(body)
    c.clip()
    c.addPath(round(103, 103, 818, 818, 183))
    c.setStrokeColor(rgb(0xffffff, 0.14))
    c.setLineWidth(6)
    c.strokePath()
    c.restoreGState()
}

for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = points * scale
        let c = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        c.scaleBy(x: CGFloat(size) / 1024, y: CGFloat(size) / 1024)
        draw(c, small: size <= 64)
        let png = NSBitmapImageRep(cgImage: c.makeImage()!).representation(using: .png, properties: [:])!
        try! png.write(to: URL(fileURLWithPath: "\(out)/icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"))
    }
}
