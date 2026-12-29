import SwiftUI
#if os(macOS)
import AppKit
public typealias ThemeColor = NSColor
#else
import UIKit
public typealias ThemeColor = UIColor
#endif

/// Plain neutral grays, a step softer than the system's: off-white and off-black rather
/// than pure white and black, with the system's own accent color. The web panes use the
/// same palette, in `web/src/app.css`.
public enum Theme {
    /// The window's background, behind the cards.
    public static let panel = color(light: 0xFCFCFC, dark: 0x212121)
    public static let text = color(light: 0x2B2B2B, dark: 0xD8D8D8)
    public static let secondaryText = color(light: 0x7A7A7A, dark: 0x8C8C8C)
    public static let tertiaryText = color(light: 0xB5B5B5, dark: 0x5C5C5C)
    /// Under a header button while the pointer is over it.
    public static let fill = color(light: 0xEBEBEB, dark: 0x2B2B2B)

    private static func color(light: UInt32, dark: UInt32) -> ThemeColor {
        #if os(macOS)
        NSColor(name: nil) { appearance in
            srgb(appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light)
        }
        #else
        UIColor { traits in srgb(traits.userInterfaceStyle == .dark ? dark : light) }
        #endif
    }

    private static func srgb(_ hex: UInt32) -> ThemeColor {
        let red = CGFloat(hex >> 16 & 0xff) / 255, green = CGFloat(hex >> 8 & 0xff) / 255, blue = CGFloat(hex & 0xff) / 255
        #if os(macOS)
        return NSColor(srgbRed: red, green: green, blue: blue, alpha: 1)
        #else
        // UIKit's red, green and blue are sRGB's.
        return UIColor(red: red, green: green, blue: blue, alpha: 1)
        #endif
    }
}

public extension Color {
    /// A color of `Theme`, following light and dark mode.
    init(theme color: ThemeColor) {
        #if os(macOS)
        self.init(nsColor: color)
        #else
        self.init(uiColor: color)
        #endif
    }
}

public extension ShapeStyle where Self == Color {
    static var themeText: Color { Color(theme: Theme.text) }
    static var themeSecondaryText: Color { Color(theme: Theme.secondaryText) }
    static var themeTertiaryText: Color { Color(theme: Theme.tertiaryText) }
}
