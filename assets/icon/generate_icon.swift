import AppKit
import CoreGraphics
import Foundation

let outPath = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon_1024.png"
let size: CGFloat = 1024

let colorSpace = CGColorSpaceCreateDeviceRGB()
guard let ctx = CGContext(
    data: nil,
    width: Int(size),
    height: Int(size),
    bitsPerComponent: 8,
    bytesPerRow: 0,
    space: colorSpace,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else {
    fatalError("Failed to create CGContext")
}

ctx.setAllowsAntialiasing(true)
ctx.setShouldAntialias(true)

func cgColor(_ hex: UInt32, _ alpha: CGFloat = 1.0) -> CGColor {
    let r = CGFloat((hex >> 16) & 0xff) / 255.0
    let g = CGFloat((hex >> 8) & 0xff) / 255.0
    let b = CGFloat(hex & 0xff) / 255.0
    return CGColor(colorSpace: colorSpace, components: [r, g, b, alpha])!
}

// macOS Big Sur+ icon inset (~100px margin around 824x824 squircle)
let inset: CGFloat = 100
let rect = CGRect(x: inset, y: inset, width: size - inset * 2, height: size - inset * 2)
let radius: CGFloat = 186
let squircle = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)

// Outer drop shadow
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -18), blur: 36, color: cgColor(0x000000, 0.45))
ctx.addPath(squircle)
ctx.setFillColor(cgColor(0x161922, 1.0))
ctx.fillPath()
ctx.restoreGState()

// Clip to squircle for background + interior graphics
ctx.saveGState()
ctx.addPath(squircle)
ctx.clip()

// Deep slate gradient background matching GitVein dark palette
let bgColors = [cgColor(0x232938), cgColor(0x151821), cgColor(0x0f1219)] as CFArray
let bgGrad = CGGradient(colorsSpace: colorSpace, colors: bgColors, locations: [0.0, 0.55, 1.0])!
ctx.drawLinearGradient(
    bgGrad,
    start: CGPoint(x: rect.minX, y: rect.maxY),
    end: CGPoint(x: rect.maxX, y: rect.minY),
    options: []
)

// Subtle radial glow behind the graph veins
let glowColors = [cgColor(0x5b9cf6, 0.22), cgColor(0x4cc38a, 0.08), cgColor(0x14161b, 0.0)] as CFArray
let glowGrad = CGGradient(colorsSpace: colorSpace, colors: glowColors, locations: [0.0, 0.5, 1.0])!
ctx.drawRadialGradient(
    glowGrad,
    startCenter: CGPoint(x: 490, y: 540),
    startRadius: 0,
    endCenter: CGPoint(x: 512, y: 512),
    endRadius: 420,
    options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
)

// Subtle top highlight rim
ctx.saveGState()
ctx.addPath(squircle)
ctx.setStrokeColor(cgColor(0xffffff, 0.14))
ctx.setLineWidth(6)
ctx.strokePath()
ctx.restoreGState()

// Draw GitVein commit graph veins (3 harmonious Bezier lanes)
// Note: CGContext has origin at bottom-left
ctx.setLineCap(.round)
ctx.setLineJoin(.round)

let mainX: CGFloat = 355
let branchX: CGFloat = 565
let featureX: CGFloat = 685

// Lane 1 (main trunk - vibrant blue #5b9cf6)
ctx.saveGState()
ctx.setShadow(offset: .zero, blur: 22, color: cgColor(0x5b9cf6, 0.55))
ctx.setStrokeColor(cgColor(0x5b9cf6))
ctx.setLineWidth(44)
ctx.move(to: CGPoint(x: mainX, y: 270))
ctx.addLine(to: CGPoint(x: mainX, y: 745))
ctx.strokePath()
ctx.restoreGState()

// Lane 2 (emerald branch #4cc38a branching off main at y=340 and merging back at y=735)
ctx.saveGState()
ctx.setShadow(offset: .zero, blur: 22, color: cgColor(0x4cc38a, 0.50))
ctx.setStrokeColor(cgColor(0x4cc38a))
ctx.setLineWidth(40)
ctx.move(to: CGPoint(x: mainX, y: 315))
ctx.addCurve(
    to: CGPoint(x: branchX, y: 470),
    control1: CGPoint(x: mainX, y: 415),
    control2: CGPoint(x: branchX, y: 380)
)
ctx.addLine(to: CGPoint(x: branchX, y: 575))
ctx.addCurve(
    to: CGPoint(x: mainX, y: 735),
    control1: CGPoint(x: branchX, y: 665),
    control2: CGPoint(x: mainX, y: 645)
)
ctx.strokePath()
ctx.restoreGState()

// Lane 3 (violet vein #b084f5 branching off emerald at y=475 up to y=670)
ctx.saveGState()
ctx.setShadow(offset: .zero, blur: 20, color: cgColor(0xb084f5, 0.50))
ctx.setStrokeColor(cgColor(0xb084f5))
ctx.setLineWidth(34)
ctx.move(to: CGPoint(x: branchX, y: 465))
ctx.addCurve(
    to: CGPoint(x: featureX, y: 585),
    control1: CGPoint(x: branchX, y: 535),
    control2: CGPoint(x: featureX, y: 515)
)
ctx.addLine(to: CGPoint(x: featureX, y: 675))
ctx.strokePath()
ctx.restoreGState()

// Helper to draw glowing commit node ring
func drawNode(x: CGFloat, y: CGFloat, r: CGFloat, ringHex: UInt32, coreHex: UInt32) {
    ctx.saveGState()
    ctx.setShadow(offset: .zero, blur: 18, color: cgColor(ringHex, 0.65))
    ctx.setFillColor(cgColor(ringHex))
    ctx.fillEllipse(in: CGRect(x: x - r, y: y - r, width: r * 2, height: r * 2))
    ctx.restoreGState()

    let inner = r * 0.50
    ctx.setFillColor(cgColor(coreHex))
    ctx.fillEllipse(in: CGRect(x: x - inner, y: y - inner, width: inner * 2, height: inner * 2))
}

// Commit nodes
drawNode(x: mainX, y: 270, r: 44, ringHex: 0x5b9cf6, coreHex: 0x151821)
drawNode(x: mainX, y: 515, r: 44, ringHex: 0x5b9cf6, coreHex: 0x151821)
drawNode(x: mainX, y: 745, r: 50, ringHex: 0x75b3ff, coreHex: 0xe5e9f2)
drawNode(x: branchX, y: 555, r: 42, ringHex: 0x4cc38a, coreHex: 0x151821)
drawNode(x: featureX, y: 675, r: 40, ringHex: 0xb084f5, coreHex: 0x151821)

ctx.restoreGState()

guard let cgImg = ctx.makeImage() else {
    fatalError("Failed to create CGImage")
}
let rep = NSBitmapImageRep(cgImage: cgImg)
guard let pngData = rep.representation(using: .png, properties: [:]) else {
    fatalError("Failed to encode PNG")
}
try pngData.write(to: URL(fileURLWithPath: outPath))
print("Wrote icon to \(outPath)")
