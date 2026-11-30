// Renders the macOS app icon on Apple's template: 1024 canvas, 824 tile
// centered (100 px margin), continuous-corner (superellipse) mask, soft
// drop shadow. The Dock shows an .icns as drawn, so artwork that fills the
// whole canvas looks bigger than every other app. Windows and Linux keep the
// full-bleed icons in src-tauri/icons/.
//
// Regenerate src-tauri/icons/macos/ from the artwork:
//   swift scripts/make-macos-icon.swift icon.png src-tauri/icons/macos/icon.png
//   mkdir -p /tmp/pebble.iconset && for s in 16 32 128 256 512; do
//     sips -z $s $s src-tauri/icons/macos/icon.png --out /tmp/pebble.iconset/icon_${s}x${s}.png
//     sips -z $((s*2)) $((s*2)) src-tauri/icons/macos/icon.png --out /tmp/pebble.iconset/icon_${s}x${s}@2x.png
//   done
//   iconutil -c icns /tmp/pebble.iconset -o src-tauri/icons/macos/icon.icns
import AppKit
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
guard args.count == 3,
      let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: args[1]) as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
    fputs("usage: swift scripts/make-macos-icon.swift <source.png> <out.png>\n", stderr); exit(1)
}

let canvas = 1024.0
let tile = CGRect(x: 100, y: 100, width: 824, height: 824)

// Superellipse |x|^n + |y|^n = 1 (n = 5) approximates Apple's icon shape.
func squircle(in r: CGRect, n: Double = 5) -> CGPath {
    let path = CGMutablePath()
    let a = r.width / 2, b = r.height / 2, cx = r.midX, cy = r.midY
    let steps = 1440
    for i in 0...steps {
        let t = Double(i) / Double(steps) * 2 * .pi
        let c = cos(t), s = sin(t)
        let x = cx + a * (c < 0 ? -1 : 1) * pow(abs(c), 2 / n)
        let y = cy + b * (s < 0 ? -1 : 1) * pow(abs(s), 2 / n)
        if i == 0 { path.move(to: CGPoint(x: x, y: y)) } else { path.addLine(to: CGPoint(x: x, y: y)) }
    }
    path.closeSubpath()
    return path
}

let space = CGColorSpace(name: CGColorSpace.sRGB)!
guard let ctx = CGContext(data: nil, width: Int(canvas), height: Int(canvas), bitsPerComponent: 8,
                          bytesPerRow: 0, space: space,
                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { exit(1) }
ctx.interpolationQuality = .high
let shape = squircle(in: tile)

// Shadow: drawn once under the tile, inside the 100 px margin.
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -10), blur: 24,
              color: CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 0.28))
ctx.addPath(shape)
ctx.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1))
ctx.fillPath()
ctx.restoreGState()

// Artwork, scaled into the tile and clipped to the shape.
ctx.saveGState()
ctx.addPath(shape)
ctx.clip()
ctx.draw(image, in: tile)
ctx.restoreGState()

guard let out = ctx.makeImage(),
      let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: args[2]) as CFURL,
                                                 UTType.png.identifier as CFString, 1, nil) else { exit(1) }
CGImageDestinationAddImage(dest, out, nil)
exit(CGImageDestinationFinalize(dest) ? 0 : 1)
