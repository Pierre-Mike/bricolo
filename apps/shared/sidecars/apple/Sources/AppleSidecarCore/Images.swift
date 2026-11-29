import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Decodes a picture upright: the EXIF orientation is applied, so boxes and
/// cut-outs match the picture as people see it.
public func decodeImage(_ data: Data) -> CGImage? {
    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
          CGImageSourceGetCount(source) > 0,
          let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = props[kCGImagePropertyPixelWidth] as? Int,
          let height = props[kCGImagePropertyPixelHeight] as? Int
    else { return nil }
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: max(width, height),
        kCGImageSourceShouldCacheImmediately: true,
    ]
    return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
}

public func pngData(_ image: CGImage) -> Data? {
    let out = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(out, UTType.png.identifier as CFString, 1, nil) else {
        return nil
    }
    CGImageDestinationAddImage(dest, image, nil)
    guard CGImageDestinationFinalize(dest) else { return nil }
    return out as Data
}

public func dataURL(_ image: CGImage) -> String? {
    pngData(image).map { "data:image/png;base64," + $0.base64EncodedString() }
}

/// A Vision box (normalized, bottom-left origin) as pixels with a top-left
/// origin: [x1, y1, x2, y2].
public func pixelBox(_ rect: CGRect, width: Int, height: Int) -> [Int] {
    let w = Double(width), h = Double(height)
    let x1 = (rect.minX * w).rounded(), x2 = (rect.maxX * w).rounded()
    let y1 = ((1 - rect.maxY) * h).rounded(), y2 = ((1 - rect.minY) * h).rounded()
    func clamp(_ v: Double, _ hi: Double) -> Int { Int(min(max(v, 0), hi)) }
    return [clamp(x1, w), clamp(y1, h), clamp(x2, w), clamp(y2, h)]
}

/// A number for JSON with `places` decimals, written as such: 0.813, not
/// 0.81299999999999994.
public func rounded<T: BinaryFloatingPoint>(_ value: T, _ places: Int = 3) -> NSDecimalNumber {
    let v = Double(value)
    return v.isFinite ? NSDecimalNumber(string: String(format: "%.\(places)f", v)) : 0
}
